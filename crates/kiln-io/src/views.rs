//! What a camera shows, in one line for an agent ([`report`]), and what goes wrong while it plays ([`check`]).
use crate::shots::{add, bounds, dot, evenly, halves, len, mul, places, sub, Solved, World, V};
use crate::stage::Film;
use crate::{glb::Assets, Error};
use kiln_ir::{math, moves::MoveKind, shot::*, Camera, Id, Mode, ObjKind, Proj, Prop, Scene, Track};
use kiln_lang::num::fmt_f32;
use std::collections::HashSet;

/// A camera's view of its subject at one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub of: Vec<Id>,
    /// Left, right, bottom, top of the subject in the picture, -1..1.
    pub edges: [f64; 4],
    /// The part of its surface in the picture that nothing else hides.
    pub visible: f64,
    /// What hides the most of it, also behind something else that does.
    pub blocker: Option<Id>,
    /// Metres along the view to its middle.
    pub dist: f64,
    /// Radius in pixels by which its middle is blurred.
    pub blur: f64,
    /// Something is nearer to the camera than its near plane.
    pub tight: Option<Id>,
    /// How far away its farthest point is, when that is beyond the far plane.
    pub beyond: Option<f64>,
    /// The camera stands in it.
    inside: bool,
}

impl Look {
    /// Parts of the picture's width and height it takes, cut at the edges.
    fn takes(&self) -> [f64; 2] {
        let e = self.edges.map(|v| v.clamp(-1.0, 1.0));
        [0.5 * (e[1] - e[0]), 0.5 * (e[3] - e[2])]
    }
    fn lost(&self) -> bool {
        let e = self.edges;
        self.dist <= 0.0 || e[0] >= 1.0 || e[1] <= -1.0 || e[2] >= 1.0 || e[3] <= -1.0
    }
    fn cut(&self) -> Vec<&'static str> {
        let e = self.edges;
        [(e[0] < -1.005, "left"), (e[1] > 1.005, "right"), (e[3] > 1.005, "top"), (e[2] < -1.005, "bottom")]
            .into_iter()
            .filter_map(|(on, n)| on.then_some(n))
            .collect()
    }
}

/// The camera at one frame: place, turn, and the values that take keys.
struct Eye {
    p: V,
    r: V,
    u: V,
    f: V,
    cam: Camera,
}

fn eye(w: &World<'_>, id: Id, c: &Camera, tracks: &[Track], frame: f64) -> Option<Eye> {
    let m = w.at.get(&id)?;
    let col = |k: usize| -> V {
        let v = [m[0][k], m[1][k], m[2][k]];
        mul(v, 1.0 / len(v).max(1e-9))
    };
    let mut cam = c.clone();
    for t in tracks.iter().filter(|t| t.target == id) {
        let v = crate::extras::sample_at(t, frame as f32, w.s.timeline.fps);
        match (t.prop, cam.dof.as_mut()) {
            (Prop::Lens, _) => cam.lens = v[0],
            (Prop::Shift, _) => cam.shift = [v[0], v[1]],
            (Prop::Focus, Some(d)) => d.focus = v[0],
            (Prop::Fstop, Some(d)) => d.fstop = v[0],
            _ => {}
        }
    }
    Some(Eye { p: [m[0][3], m[1][3], m[2][3]], r: col(0), u: col(1), f: mul(col(2), -1.0), cam })
}

/// [`subject`] of a camera where it stands.
pub(crate) fn about(w: &World<'_>, id: Id, c: &Camera) -> Vec<Id> {
    eye(w, id, c, &[], 0.0).map_or(vec![], |e| subject(w, id, c, &e))
}

/// What a camera is about: what its shot, its focus or its moves name, else the mesh nearest to the middle of its picture.
fn subject(w: &World<'_>, id: Id, c: &Camera, e: &Eye) -> Vec<Id> {
    if let Some(s) = &c.shot {
        match (s.recipe, s.of.as_slice()) {
            (Some(Recipe::Pov), [_, rest @ ..]) if !rest.is_empty() => return rest.to_vec(),
            (Some(Recipe::Pov), _) => {}
            (_, []) => return w.content(),
            (_, of) => return of.to_vec(),
        }
    }
    if let Some(Sharp::On(o)) = c.sharp {
        return vec![o];
    }
    let moves = w.s.object(id).map_or(&[][..], |o| &o.moves);
    let named = moves.iter().rev().filter(|m| m.kind != MoveKind::Pov).find_map(|m| m.of);
    if let Some(o) = c.dof.as_ref().and_then(|d| d.focus_obj).or(named).filter(|o| *o != id) {
        return vec![o];
    }
    let half = halves(&e.cam, w.s.render.res);
    let score = |b: &crate::shots::Body| {
        let (m, r) = (mul(add(b.lo, b.hi), 0.5), 0.5 * len(sub(b.hi, b.lo)));
        let d = sub(m, e.p);
        let z = dot(d, e.f);
        // grounds and rooms the camera is in are not what it shows
        let big = r > 0.8 * len(d);
        (z > 1e-3 && !big).then(|| {
            let size = r / z / half[1];
            // what is wider than the picture is more likely what stands behind
            size.min(0.5) - 0.4 * (size - 1.0).clamp(0.0, 1.0) - (dot(d, e.r) / z / half[0]).hypot(dot(d, e.u) / z / half[1])
        })
    };
    let best = w.bodies.iter().filter_map(|b| Some((score(b)?, b.id))).max_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, mut id)) = best.filter(|b| b.0 > -1.2) else { return vec![] };
    // a part stands for the whole it hangs on, unless that is the place the camera is in
    while let Some(up) = w.s.object(id).and_then(|o| o.parent) {
        let (lo, hi) = bounds(&w.cloud(up));
        if 0.5 * len(sub(hi, lo)) > 0.6 * len(sub(mul(add(lo, hi), 0.5), e.p)) {
            break;
        }
        id = up;
    }
    vec![id]
}

/// Places on a subject that are looked at, and on one that is hidden in part when its number is said: there it has to be right.
const SPOTS: usize = 64;
const MORE: usize = 256;

/// How much of these spots (each with the area it stands for) the camera sees, 0..1, and what hides the most of the rest.
fn shown(w: &World<'_>, spots: &[(V, f64)], own: &dyn Fn(Id) -> bool, e: &Eye, flat: bool) -> (f64, Option<Id>) {
    // nothing nearer than the near plane is in the picture: clip= can cut a wall away
    let near = f64::from(e.cam.near(w.s.render.mode));
    let (mut seen, mut all) = (0.0, 0.0);
    let mut by: Vec<(Id, f64)> = vec![];
    for (p, area) in spots {
        all += area;
        let d = sub(*p, e.p);
        let z = dot(d, e.f);
        if z <= near || z > f64::from(e.cam.clip[1]) {
            continue;
        }
        let from = if flat { sub(*p, mul(e.f, z - near)) } else { add(e.p, mul(d, near / z)) };
        let to = add(from, mul(sub(*p, from), 0.998));
        // everything in the way, not only the first
        let mut way: Vec<Id> = vec![];
        while let Some((_, id)) = w.sees(from, to, &|i| own(i) || way.contains(&i)).filter(|_| way.len() < 8) {
            way.push(id);
            match by.iter_mut().find(|b| b.0 == id) {
                Some(b) => b.1 += area,
                None => by.push((id, *area)),
            }
        }
        seen += if way.is_empty() { *area } else { 0.0 };
    }
    (if all > 0.0 { seen / all } else { 0.0 }, by.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0))).map(|b| b.0))
}

fn look(w: &World<'_>, of: &[Id], part: Option<&Shot>, e: &Eye, most: usize) -> Option<Look> {
    let part = part.filter(|s| s.recipe != Some(Recipe::Pov));
    let (points, parts) = match part.and_then(|s| crate::shots::want(w, s)) {
        Some(p) => (p.points, p.parts),
        None => (of.iter().flat_map(|o| w.cloud(*o)).collect(), vec![(w.family(of), f64::MIN)]),
    };
    if points.is_empty() {
        return None;
    }
    let c = &e.cam;
    let flat = c.proj == Proj::Ortho;
    let (half, res) = (halves(c, w.s.render.res), w.s.render.res.map(f64::from));
    let long = res[0].max(res[1]);
    let shift = [2.0 * f64::from(c.shift[0]) * long / res[0], 2.0 * f64::from(c.shift[1]) * long / res[1]];
    let mut edges = [f64::MAX, f64::MIN, f64::MAX, f64::MIN];
    let mut deepest = 0.0f64;
    // its place in the picture, and how deep
    let place = |p: &V| {
        let d = sub(*p, e.p);
        let z = dot(d, e.f);
        let s = if flat { [0.5 * f64::from(c.ortho_scale), 0.5 * f64::from(c.ortho_scale) * half[1] / half[0]] } else { half.map(|h| h * z) };
        ((z > 1e-4).then(|| [dot(d, e.r) / s[0] - shift[0], dot(d, e.u) / s[1] - shift[1]]), z)
    };
    for p in &points {
        let (at, z) = place(p);
        if let Some(q) = at {
            edges = [edges[0].min(q[0]), edges[1].max(q[0]), edges[2].min(q[1]), edges[3].max(q[1])];
        }
        deepest = deepest.max(z);
    }
    // of what is in the picture: a part outside of it is cut, not hidden
    let inside = |p: &V| place(p).0.is_some_and(|q| q[0].abs() <= 1.0 && q[1].abs() <= 1.0);
    let mut spots = w.surface(&parts);
    spots.retain(|s| inside(&s.p));
    let mut some = evenly(&spots, SPOTS);
    if some.is_empty() {
        // no faces (hair, a wire): its points
        let own: Vec<V> = points.iter().filter(|p| inside(p)).copied().collect();
        some = own.iter().step_by(own.len().div_ceil(SPOTS).max(1)).map(|p| (*p, 1.0)).collect();
    }
    let own = w.of(of);
    let (mut seen, mut by) = shown(w, &some, &own, e, flat);
    if by.is_some() && seen > 0.0 && most > SPOTS && spots.len() > some.len() {
        (seen, by) = shown(w, &evenly(&spots, most), &own, e, flat);
    }
    let (lo, hi) = bounds(&points);
    let dist = dot(sub(mul(add(lo, hi), 0.5), e.p), e.f);
    let blur = c.dof.as_ref().filter(|_| dist > 0.0).map_or(0.0, |d| {
        let focus = d.focus_obj.map_or(f64::from(d.focus), |o| w.at.get(&o).map_or(1.0, |m| dot(sub([m[0][3], m[1][3], m[2][3]], e.p), e.f)));
        let lens = f64::from(c.lens) * 1e-3;
        let r = 0.5 * lens / f64::from(d.fstop.max(1e-3));
        r * ((dist - focus) / dist).abs() * res[0] / (2.0 * half[0] * focus.max(1e-3))
    });
    let near = f64::from(c.clip[0]).clamp(0.02, 0.1);
    let mut tight = None;
    for d in [e.f, e.r, e.u, mul(e.r, -1.0), mul(e.u, -1.0), mul(e.f, -1.0)] {
        tight = tight.or(w.hit(e.p, add(e.p, mul(d, near)), &|_| false).map(|h| h.1));
    }
    let beyond = (deepest > f64::from(c.clip[1])).then_some(deepest);
    let inside = (0..3).all(|k| (lo[k]..=hi[k]).contains(&e.p[k]));
    Some(Look { of: of.to_vec(), edges, visible: seen, blocker: by, dist, blur, tight, beyond, inside })
}

/// Which side of a thing a camera sees; its front is its own -Y.
fn side(w: &World<'_>, of: &[Id], e: &Eye) -> Option<&'static str> {
    let [one] = of else { return None };
    let (m, (lo, hi)) = (w.at.get(one)?, bounds(&w.cloud(*one)));
    let d = if e.cam.proj == Proj::Ortho { mul(e.f, -1.0) } else { sub(e.p, mul(add(lo, hi), 0.5)) };
    let flat = d[0].hypot(d[1]);
    if d[2].abs() > 1.8 * flat {
        return Some(if d[2] > 0.0 { "above" } else { "below" });
    }
    let front = [-m[0][1], -m[1][1]];
    let turn = (front[0] * d[1] - front[1] * d[0]).atan2(front[0] * d[0] + front[1] * d[1]).to_degrees();
    const SIDES: [&str; 8] = ["its front", "its front left", "its left", "its back left", "behind", "its back right", "its right", "its front right"];
    Some(SIDES[(turn / 45.0).round().rem_euclid(8.0) as usize % 8])
}

/// Walls and floors whose end is in the picture with nothing but the plain colour of the world behind it, and at which side. A
/// ground that ends near the horizon is none, nor is anything under a sky picture or in fog.
fn set_ends(w: &World<'_>, of: &[Id], e: &Eye) -> Vec<(Id, &'static str)> {
    const N: [usize; 2] = [40, 24];
    let world = &w.s.world;
    if world.hdri.is_some() || world.fog.is_some() || e.cam.proj != Proj::Persp || of.is_empty() {
        return vec![];
    }
    let (lo, hi) = bounds(&of.iter().flat_map(|o| w.cloud(*o)).collect::<Vec<_>>());
    let size = (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max);
    let far = dot(sub(mul(add(lo, hi), 0.5), e.p), e.f);
    let own = w.of(of);
    // large and thin: a floor (true) or a wall
    let is_piece = |id: Id| -> Option<bool> {
        let m = w.at.get(&id).filter(|_| !own(id))?;
        let back = math::mat4_affine_inverse(m)?;
        let (lo, hi) = bounds(&w.points_of(id).iter().map(|p| math::mat4_point(&back, *p)).collect::<Vec<_>>());
        let col = |k: usize| [m[0][k], m[1][k], m[2][k]];
        let long: V = std::array::from_fn(|k| (hi[k] - lo[k]) * len(col(k)));
        let thin = (0..3).min_by(|a, b| long[*a].total_cmp(&long[*b]))?;
        let least = (0..3).filter(|k| *k != thin).map(|k| long[k]).fold(f64::MAX, f64::min);
        (long[thin] < 0.1 * least && least > 1.2 * size).then(|| col(thin)[2].abs() > 0.7 * len(col(thin)))
    };
    let half = halves(&e.cam, w.s.render.res);
    let res = w.s.render.res.map(f64::from);
    let shift = [0, 1].map(|k| 2.0 * f64::from(e.cam.shift[k]) * res[0].max(res[1]) / res[k]);
    let near = f64::from(e.cam.near(w.s.render.mode));
    let ray = |x: usize, y: usize| -> (V, Option<(f64, Id)>) {
        let at = [(x as f64 + 0.5) / N[0] as f64 * 2.0 - 1.0 + shift[0], 1.0 - (y as f64 + 0.5) / N[1] as f64 * 2.0 + shift[1]];
        let d = add(e.f, add(mul(e.r, at[0] * half[0]), mul(e.u, at[1] * half[1])));
        (d, w.sees(add(e.p, mul(d, near)), add(e.p, mul(d, 1e4)), &|_| false).map(|h| (near + h.0 * (1e4 - near), h.1)))
    };
    let all: Vec<_> = (0..N[0] * N[1]).map(|i| ray(i % N[0], i / N[0])).collect();
    let mut known: Vec<(Id, Option<bool>)> = vec![];
    let mut out: Vec<(Id, &'static str, usize)> = vec![];
    for (i, (d, h)) in all.iter().enumerate() {
        let Some((z, id)) = h else { continue };
        let (x, y) = (i % N[0], i / N[0]);
        let open = |on: bool, j: usize| on && all[j].1.is_none();
        let sides = [
            (open(x > 0, i.wrapping_sub(1)), "left"),
            (open(x + 1 < N[0], (i + 1) % all.len()), "right"),
            (open(y > 0, i.wrapping_sub(N[0])), "top"),
        ];
        for (_, at) in sides.into_iter().filter(|s| s.0) {
            let piece = known.iter().find(|k| k.0 == *id).map(|k| k.1).unwrap_or_else(|| {
                known.push((*id, is_piece(*id)));
                known[known.len() - 1].1
            });
            let at = match piece {
                // 3.5 degrees under the horizon
                Some(true) if at == "top" && -d[2] > 0.06 * d[0].hypot(d[1]) => "far end",
                Some(false) if *z > far => at,
                _ => continue,
            };
            match out.iter_mut().find(|o| (o.0, o.1) == (*id, at)) {
                Some(o) => o.2 += 1,
                None => out.push((*id, at, 1)),
            }
        }
    }
    out.retain(|o| o.2 > 1);
    out.sort_by_key(|o| std::cmp::Reverse(o.2));
    out.into_iter().map(|o| (o.0, o.1)).collect()
}

pub(crate) fn n(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}
fn pct(v: f64) -> i64 {
    (100.0 * v).round() as i64
}

/// `pos=… rot=…` of the best place for a view like `c` has now, but free.
fn better(w: &World<'_>, id: Id, c: &Camera, l: &Look, e: &Eye) -> Option<String> {
    let front = w.at.get(l.of.first()?).map(|m| [-m[0][1], -m[1][1], 0.0])?;
    let cloud = w.cloud(l.of[0]);
    let (lo, hi) = bounds(&cloud);
    let back = sub(e.p, mul(add(lo, hi), 0.5));
    let side = (front[0] * back[1] - front[1] * back[0]).atan2(front[0] * back[0] + front[1] * back[1]).to_degrees();
    let fill = 0.5 * (l.edges[3] - l.edges[2]);
    let size = Size::ALL.into_iter().take(3).min_by(|a, b| (a.figure()[1] - fill).abs().total_cmp(&(b.figure()[1] - fill).abs()))?;
    let shot = c.shot.clone().unwrap_or(Shot { size, of: l.of.clone(), side: side as f32, ..Shot::default() });
    let s = places(&w.with(id, shot), id, 1).pop().filter(|s| s.visible > l.visible + 0.1)?;
    Some(w.words(id, s.pos, s.quat))
}

/// f-stop, what is sharp and how soft the rest is; and whether the subject is sharp. `None` without a blur.
fn depth(w: &World<'_>, c: &Camera, l: &Look, e: &Eye) -> Option<(String, bool)> {
    let d = e.cam.dof.as_ref().filter(|_| c.proj == Proj::Persp)?;
    let far = |p: V| dot(sub(p, e.p), e.f);
    let focus = d.focus_obj.and_then(|o| w.at.get(&o)).map_or(f64::from(d.focus), |m| far([m[0][3], m[1][3], m[2][3]])).max(1e-3);
    let (half, lens, stop) = (halves(&e.cam, w.s.render.res), f64::from(e.cam.lens), f64::from(d.fstop));
    let [a, b] = crate::focus::sharp_range(lens, stop, half[0], focus);
    // sharp when nearly all of it is
    let ok = |p: &[V]| {
        let z: Vec<f64> = p.iter().map(|p| far(*p)).filter(|z| *z > 0.0).collect();
        z.iter().filter(|z| (0.98 * a..=1.02 * b).contains(*z)).count() * 20 >= z.len() * 19
    };
    let part = c.shot.as_ref().filter(|s| s.recipe != Some(Recipe::Pov)).and_then(|s| crate::shots::want(w, s)).map(|p| p.points);
    let mut said = vec![];
    let mut fine = true;
    for i in l.of.iter().take(3) {
        let yes = ok(&part.clone().filter(|_| l.of.len() == 1).unwrap_or_else(|| w.cloud(*i)));
        fine &= yes;
        said.push((*i, yes));
    }
    // the two largest others in the picture
    let (own, held): (_, HashSet<Id>) = (w.of(&l.of), l.of.iter().flat_map(|i| std::iter::successors(Some(*i), |i| w.above(*i))).collect());
    let others: HashSet<Id> = w.content().into_iter().filter(|i| !own(*i) && !held.contains(i)).collect();
    let mut more: Vec<(f64, Id)> = w.bodies.iter().filter(|b| others.contains(&b.id)).filter_map(|b| {
        let (m, z) = (sub(mul(add(b.lo, b.hi), 0.5), e.p), far(mul(add(b.lo, b.hi), 0.5)));
        let at = [dot(m, e.r) / half[0], dot(m, e.u) / half[1]];
        (z > 0.0 && at.iter().all(|v| v.abs() < z)).then(|| (len(sub(b.hi, b.lo)) / z, b.id))
    }).collect();
    more.sort_by(|a, b| b.0.total_cmp(&a.0));
    said.extend(more.iter().take(2).map(|m| (m.1, ok(&w.cloud(m.1)))));
    let name = |i: Id| w.s.object(i).map_or("?", |o| o.name.as_str());
    let said = said.iter().map(|(i, y)| format!("{} {}", name(*i), if *y { "yes" } else { "no" })).collect::<Vec<_>>().join(", ");
    let range = if b.is_finite() && b < 1e3 { format!("{} to {} m", n(a), n(b)) } else { format!("from {} m on", n(a)) };
    let back = crate::focus::behind(w, &l.of, [e.p, e.r, e.u, e.f], half, l.dist);
    let soft = 100.0 * crate::focus::blur_width(lens, stop, half[0], focus, back);
    let stop = if stop >= 10.0 { format!("{stop:.0}") } else { n((stop * 10.0).round() / 10.0) };
    Some((format!("f/{stop} {}m, sharp {range}: {said}; background blur {soft:.1}% of the width", n(l.dist)), fine))
}

fn line(w: &World<'_>, id: Id, c: &Camera, l: &Look, e: &Eye, moved: Option<([f64; 2], bool)>) -> String {
    let name = |i: Id| w.s.object(i).map_or("?", |o| o.name.as_str());
    let mut of = l.of.iter().take(3).map(|i| name(*i)).collect::<Vec<_>>().join("/");
    if l.of.len() > 3 {
        of += &format!(" +{}", l.of.len() - 3);
    }
    // composed for another frame than the first: that is said
    let (cam, start) = (name(id), w.s.timeline.start);
    let me = kiln_lang::edit::name(cam);
    let head = if w.frame as i32 == start { cam.to_string() } else { format!("{cam} at f{}", w.frame) };
    if l.lost() {
        let d = sub(w.cloud(l.of[0]).first().copied().unwrap_or(e.p), e.p);
        let fix = better(w, id, c, l, e).unwrap_or_else(|| {
            let turn = [std::f64::consts::FRAC_PI_2 + d[2].atan2(d[0].hypot(d[1])), 0.0, (-d[0]).atan2(d[1])];
            let t = w.words(id, e.p, math::euler_to_quat(turn));
            t[t.find("rot=").unwrap_or(0)..].to_string()
        });
        return format!("{head}: {of} is not in the picture; fix: cam {me} {fix}");
    }
    let t = l.takes();
    let part = c.shot.as_ref().filter(|s| s.size >= Size::MediumWide || s.recipe.is_some()).map_or(String::new(), |s| format!(" {}", s.recipe.map_or(s.size.name(), Recipe::name)));
    let mut out = format!("{head}:{part} {of} {}% high {}% wide, {}% seen", pct(t[1]), pct(t[0]), pct(l.visible));
    if let Some(s) = side(w, &l.of, e) {
        out += &format!(" from {s}");
    }
    if let (Some(b), true) = (l.blocker, l.visible < 0.95) {
        out += &format!(" ({} hides it)", name(b));
    }
    if l.beyond.is_some() {
        out += &format!(", beyond clip={},{}", n(f64::from(e.cam.clip[0])), n(f64::from(e.cam.clip[1])));
    }
    let cut = if c.shot.as_ref().is_some_and(|s| s.size >= Size::Closeup) { vec![] } else { l.cut() };
    // the lower edge goes through the body on purpose in anything nearer than a full figure
    if !cut.is_empty() {
        out += &format!(", cut {}", cut.join(" "));
    }
    let soft = depth(w, c, l, e);
    let blurred = soft.as_ref().is_some_and(|d| !d.1);
    match soft {
        Some((t, _)) => out += &format!("; {}mm {t}", n(f64::from(e.cam.lens))),
        None => out += &format!("; {}mm {}m", n(f64::from(e.cam.lens)), n(l.dist)),
    }
    if c.shot.is_some() {
        let q = w.at.get(&id).map_or([0.0, 0.0, 0.0, 1.0], |m| math::mat4_decompose(m).1);
        out += &format!(" {}", w.words(id, e.p, q));
    }
    if let Some((m, _)) = moved.filter(|m| m.0 != [0.0; 2]) {
        let mut s = vec![];
        if m[0] != 0.0 {
            s.push(format!("{}° around", n(m[0])));
        }
        if m[1] != 0.0 {
            s.push(format!("{}° {}", n(m[1].abs()), if m[1] > 0.0 { "higher" } else { "lower" }));
        }
        out += &format!(", went {} for a free view", s.join(" and "));
    }
    let ends = set_ends(w, &l.of, e);
    if !ends.is_empty() {
        let ends = ends.iter().take(3).map(|(i, at)| format!("{} ({at})", name(*i))).collect::<Vec<_>>().join(", ");
        out += &format!("; the set ends in the picture: {ends}");
    }
    let wide = l.edges[0].abs().max(l.edges[1].abs()).max(l.edges[3].abs()).max(l.edges[2].abs());
    let it = l.of.iter().map(|i| kiln_lang::edit::name(name(*i))).collect::<Vec<_>>().join(",");
    let fix = if let Some(z) = l.beyond {
        // written, a near value cuts in every renderer: 0.1 only where it stands already
        let near = if c.clip_set { e.cam.clip[0] } else { e.cam.clip[0].min(0.01) };
        Some(format!("cam {me} clip={},{}", fmt_f32(near), 10f64.powf((1.5 * z).log10().ceil())))
    } else if let Some(t) = l.tight {
        better(w, id, c, l, e).map(|b| format!("it stands in {}: cam {me} {b}", name(t)))
    } else if l.visible < 0.7 && l.blocker.is_some() {
        match (l.blocker, &c.shot) {
            // every side was tried already
            (Some(b), Some(_)) => (!l.of.iter().any(|o| w.under(*o, b))).then(|| format!("move {}, no side is free", name(b))),
            _ => better(w, id, c, l, e).map(|b| format!("cam {me} {b}")),
        }
    } else if !cut.is_empty() && c.shot.is_none() && e.cam.proj != Proj::Ortho {
        Some(format!("cam {me} lens={}", n((f64::from(e.cam.lens) * 0.92 / wide).floor().max(8.0))))
    } else if blurred && c.shot.is_none() && l.of.len() == 1 {
        Some(format!("cam {me} sharp={it}"))
    } else if t[0].max(t[1]) < 0.08 && c.shot.is_none() {
        Some(format!("cam {me} shot=full of={it}"))
    } else {
        None
    };
    fix.map_or(out.clone(), |f| format!("{out}; fix: {f}"))
}

/// What each camera shows, `(camera, subject)`: what its shot, focus or moves name, else the mesh nearest to the middle of its
/// picture. A ground or a room the camera stands in is none.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh m cube size=1\nmesh g plane size=200\nobj Ground mesh=g pos=0,90,0\nobj Cup mesh=m\nobj Far mesh=m pos=9,60,0\ncam C pos=0,-5,0.5 rot=90,0,0\n").unwrap();
/// let v = kiln_io::views::subjects(&s, &mut kiln_io::glb::Assets::new(std::path::Path::new("."))).unwrap();
/// assert_eq!(v.iter().map(|v| s.object(v.1).unwrap().name.as_str()).collect::<Vec<_>>(), ["Cup"]);
/// ```
pub fn subjects(s: &Scene, assets: &mut Assets) -> Result<Vec<(Id, Id)>, Error> {
    let film = Film::new(s, assets)?;
    let mut w = World::new(&film.stage.s, &film.all, f64::from(s.timeline.start), assets)?;
    let mut out = vec![];
    for o in &s.objects {
        let ObjKind::Camera(c) = &o.kind else { continue };
        let f = frame(&film, &mut w, o.id, c);
        w.pose(f64::from(f));
        out.extend(about(&w, o.id, c).first().map(|i| (o.id, *i)));
    }
    Ok(out)
}

/// What each camera of `s` shows, and the distance that is sharp on it at `fstop`; no distance where one of them moves, which
/// `sharp=` follows.
pub fn sharp_on(s: &Scene, fstop: f32, assets: &mut Assets) -> Result<Vec<(Id, Id, Option<f64>)>, Error> {
    let film = Film::new(s, assets)?;
    let mut w = World::new(&film.stage.s, &film.all, f64::from(s.timeline.start), assets)?;
    let mut out = vec![];
    for o in &s.objects {
        let ObjKind::Camera(c) = &o.kind else { continue };
        let f = frame(&film, &mut w, o.id, c);
        w.pose(f64::from(f));
        let Some(i) = about(&w, o.id, c).first().copied() else { continue };
        let goes = |t: &Track| matches!(t.prop, Prop::Pos | Prop::Rot | Prop::Quat | Prop::Scale) && (w.under(o.id, t.target) || w.under(i, t.target));
        let c = Camera { sharp: Some(Sharp::On(i)), dof: Some(kiln_ir::Dof { fstop, focus: 0.0, ..Default::default() }), ..c.clone() };
        let (pos, quat, _) = kiln_ir::math::mat4_decompose(&w.at[&o.id]);
        let still = !film.all.iter().any(goes);
        out.push((o.id, i, crate::focus::work(&w, &c, &[i], pos, quat).and_then(|v| v.focus).filter(|_| still)));
    }
    Ok(out)
}

/// The frame a camera is looked at: the one it was composed for.
fn frame(film: &Film, w: &mut World<'_>, cam: Id, c: &Camera) -> i32 {
    match film.solved.iter().find(|v| v.cam == cam) {
        Some(v) => v.frame,
        None => crate::shots::frame_of(w, cam, c),
    }
}

/// `c` with what was worked out for it.
fn as_is(c: &Camera, v: Option<&Solved>) -> Camera {
    let mut c = c.clone();
    if let Some(v) = v {
        crate::focus::set(&mut c, v.lens);
        crate::shots::clip(&mut c, v);
    }
    c
}

/// What [`check`] and [`report`] add when they had to do without the physics.
pub const WAITS: &str = "(the physics is not simulated yet: seen as if nothing falls; `kiln sim` or a render does it)";

/// One line for each camera (or only `cam`): how large its subject is, how much of it is seen, what is cut or hides it, and one
/// thing to change if something is wrong. Panoramas and cameras without a subject have none.
pub fn report(s: &Scene, cam: Option<Id>, assets: &mut Assets) -> Result<Vec<String>, Error> {
    let film = Film::new(s, assets)?;
    let mut out = report_on(&film, cam, assets)?;
    if film.stage.waits && !out.is_empty() {
        out.push(WAITS.into());
    }
    Ok(out)
}

/// [`report`] on a film that is worked out already.
pub fn report_on(film: &Film, cam: Option<Id>, assets: &mut Assets) -> Result<Vec<String>, Error> {
    let s = &film.stage.s;
    let mut w = World::new(s, &film.all, f64::from(s.timeline.start), assets)?;
    let mut out = vec![];
    for o in s.objects.iter().filter(|o| cam.is_none_or(|c| c == o.id)) {
        let ObjKind::Camera(c) = &o.kind else { continue };
        if c.proj == Proj::Pano || c.ray.is_some() {
            continue;
        }
        if let Some((_, why)) = film.bad.iter().find(|b| b.0 == o.id) {
            out.push(format!("! {}: {why}", o.name));
            continue;
        }
        let f = f64::from(frame(film, &mut w, o.id, c));
        w.pose(f);
        let went = film.solved.iter().find(|v| v.cam == o.id);
        let Some(e) = eye(&w, o.id, &as_is(c, went), &film.all, f) else { continue };
        let of = subject(&w, o.id, c, &e);
        if let Some(l) = look(&w, &of, c.shot.as_ref(), &e, MORE) {
            out.push(line(&w, o.id, c, &l, &e, went.map(|v| (v.moved, v.cost >= 3.0))));
        }
    }
    // a `clip=` somebody wrote cuts on purpose, Blender's own value does not
    if s.render.mode == Mode::Blender {
        let own = |c: &Cut| s.object(c.cam).is_some_and(|o| matches!(&o.kind, ObjKind::Camera(k) if !k.clip_set));
        out.extend(cuts_on(film, cam, &|c| c.near(Mode::Blender), assets)?.iter().filter(|c| own(c)).map(|c| format!("! {}", c.say(s))));
    }
    Ok(out)
}

/// What the near limit of a camera takes out of its picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    pub cam: Id,
    /// The things that are gone or have a hole, the largest first.
    pub what: Vec<Id>,
    /// The part of the picture they are missing from, 0..1, in the frame where it is most.
    pub part: f64,
    pub frame: i32,
    /// The limit, and how near the nearest of them comes in any of the frames, m.
    pub near: f64,
    pub at: f64,
}

impl Cut {
    /// It as a line, with what shows them.
    pub fn say(&self, s: &Scene) -> String {
        let name = |i: Id| s.object(i).map_or("?", |o| o.name.as_str());
        let mut what = self.what.iter().take(3).map(|i| name(*i)).collect::<Vec<_>>().join(", ");
        if self.what.len() > 3 {
            what += &format!(" +{}", self.what.len() - 3);
        }
        let (own, far) = match s.object(self.cam).map(|o| &o.kind) {
            Some(ObjKind::Camera(c)) => (c.clip_set, f64::from(c.clip[1])),
            _ => (true, 1000.0),
        };
        let why = if own { format!("clip= cuts away what is nearer than {} m", fmt_f32(self.near as f32)) } else { format!("Blender draws nothing nearer than {} m", fmt_f32(self.near as f32)) };
        // a fifth of the way to it, as a round number: between the frames looked at it may come nearer
        let z = (self.at / 5.0).clamp(1e-4, self.near);
        let ten = 10f64.powf(z.log10().floor());
        let fix = format!("cam {} clip={},{}", kiln_lang::edit::name(name(self.cam)), fmt_f32(((z / ten + 1e-3).floor() * ten) as f32), n(far));
        let part = (100.0 * self.part).round().max(1.0);
        format!("{}: {why}: {what} is missing from {part}% of the picture at f{}; to show it: {fix}", name(self.cam), self.frame)
    }
}

/// What the near limit `near` gives for each camera (or only `cam`) takes out of its picture, in a dozen frames of its film.
/// Panoramas and cameras with a lens of their own are not looked at.
pub fn cuts_on(film: &Film, cam: Option<Id>, near: &dyn Fn(&Camera) -> f32, assets: &mut Assets) -> Result<Vec<Cut>, Error> {
    const N: [usize; 2] = [40, 24];
    let s = &film.stage.s;
    let mut w: Option<World> = None;
    let mut out = vec![];
    for o in s.objects.iter().filter(|o| cam.is_none_or(|c| c == o.id)) {
        let ObjKind::Camera(c) = &o.kind else { continue };
        let to = f64::from(near(c));
        if c.proj == Proj::Pano || c.ray.is_some() || film.bad.iter().any(|b| b.0 == o.id) || to <= 1.001 * f64::from(Camera::FREE) {
            continue;
        }
        let w = match &mut w {
            Some(w) => w,
            None => w.insert(World::new(s, &film.all, f64::from(s.timeline.start), assets)?),
        };
        let own = as_is(c, film.solved.iter().find(|v| v.cam == o.id));
        // a shot that goes near a thing has a limit that fits it
        let to = if c.clip_set { to } else { to.min(f64::from(own.clip[0])) };
        let [a, b] = crate::stage::cut_of(s, o.id);
        let (mut most, mut at): (Option<Cut>, f64) = (None, to);
        for f in (a..=b).step_by(((b - a) / 11 + 1) as usize) {
            w.pose(f64::from(f));
            let Some(e) = eye(w, o.id, &own, &film.all, f64::from(f)) else { continue };
            let (half, res) = (halves(&e.cam, s.render.res), s.render.res.map(f64::from));
            let shift = [0, 1].map(|k| 2.0 * f64::from(e.cam.shift[k]) * res[0].max(res[1]) / res[k]);
            let mut by: Vec<(Id, usize)> = vec![];
            for i in 0..N[0] * N[1] {
                let x = ((i % N[0]) as f64 + 0.5) / N[0] as f64 * 2.0 - 1.0 + shift[0];
                let y = 1.0 - ((i / N[0]) as f64 + 0.5) / N[1] as f64 * 2.0 + shift[1];
                let (from, d) = if e.cam.proj == Proj::Ortho {
                    let k = 0.5 * f64::from(e.cam.ortho_scale);
                    (add(e.p, add(mul(e.r, x * k), mul(e.u, y * k * half[1] / half[0]))), e.f)
                } else {
                    (e.p, add(e.f, add(mul(e.r, x * half[0]), mul(e.u, y * half[1]))))
                };
                let Some((t, id)) = w.sees(from, add(from, mul(d, to)), &|_| false) else { continue };
                at = at.min(t * to);
                match by.iter_mut().find(|b| b.0 == id) {
                    Some(b) => b.1 += 1,
                    None => by.push((id, 1)),
                }
            }
            let part = by.iter().map(|b| b.1).sum::<usize>() as f64 / (N[0] * N[1]) as f64;
            if part > most.as_ref().map_or(0.0, |m| m.part) {
                by.sort_by_key(|b| std::cmp::Reverse(b.1));
                most = Some(Cut { cam: o.id, what: by.iter().map(|b| b.0).collect(), part, frame: f, near: to, at });
            }
        }
        out.extend(most.map(|c| Cut { at, ..c }));
    }
    Ok(out)
}

/// What the near limit of each camera takes out of its picture in the scene's own render mode, `(camera, line)`: `clip=` when
/// it is written, in Blender also Blender's 0.1 m. Kiln's own renderers cut nothing by themselves.
///
/// ```
/// let says = |mode: &str, clip: &str| {
///     let s = kiln_lang::parse(&format!("kiln 1\nscene s\nrender mode={mode}\nmesh m cube size=0.02\nobj Hand mesh=m pos=0,0.06,0\ncam C rot=90,0,0{clip}\n")).unwrap();
///     let l = kiln_io::views::cuts(&s, &mut kiln_io::glb::Assets::new(std::path::Path::new("."))).unwrap();
///     l.into_iter().map(|l| l.1).collect::<Vec<_>>().join("\n")
/// };
/// assert_eq!(says("pt", ""), "");
/// assert!(says("blender", "").starts_with("C: Blender draws nothing nearer than 0.1 m: Hand is missing from"));
/// assert!(says("pt", " clip=0.2,100").ends_with("to show it: cam C clip=0.01,100"));
/// ```
pub fn cuts(s: &Scene, assets: &mut Assets) -> Result<Vec<(Id, String)>, Error> {
    let mode = s.render.mode;
    let any = |o: &kiln_ir::Object| matches!(&o.kind, ObjKind::Camera(c) if c.near(mode) > Camera::FREE);
    if !s.objects.iter().any(any) {
        return Ok(vec![]);
    }
    let film = Film::new(s, assets)?;
    Ok(cuts_on(&film, None, &|c| c.near(mode), assets)?.iter().map(|c| (c.cam, c.say(&film.stage.s))).collect())
}

/// A camera of another program that cuts something away at the usual 0.1 m does so in Kiln too: its `clip=` is written down.
pub(crate) fn keep_near(s: &mut Scene, assets: &mut Assets) {
    if !s.objects.iter().any(|o| matches!(&o.kind, ObjKind::Camera(c) if !c.clip_set)) {
        return;
    }
    let cut = Film::new(s, assets).and_then(|f| cuts_on(&f, None, &|c| c.clip[0], assets)).unwrap_or_default();
    for o in s.objects.iter_mut().filter(|o| cut.iter().any(|c| c.cam == o.id)) {
        if let ObjKind::Camera(c) = &mut o.kind {
            c.clip_set = true;
        }
    }
}

/// Frames looked at when a film is long.
const FRAMES: usize = 240;

/// What goes wrong while a camera plays: its subject leaves the picture, is hidden or cut, the horizon jumps, the camera
/// jerks or goes through something. One line a problem, with its frames.
pub fn check(s: &Scene, cam: Option<Id>, assets: &mut Assets) -> Result<Vec<String>, Error> {
    let film = Film::new(s, assets)?;
    let mut out = check_on(&film, cam, FRAMES, assets)?;
    let named = |b: &&(Id, String)| cam.is_none_or(|c| c == b.0);
    out.extend(film.bad.iter().filter(named).map(|(i, why)| format!("{}: {why}", s.object(*i).map_or("?", |o| o.name.as_str()))));
    if film.stage.waits && !out.is_empty() {
        out.push(WAITS.into());
    }
    Ok(out)
}

/// [`check`] on a film that is worked out already, looking at no more than about `most` frames.
pub fn check_on(film: &Film, cam: Option<Id>, most: usize, assets: &mut Assets) -> Result<Vec<String>, Error> {
    let (s, tracks) = (&film.stage.s, &film.all[..]);
    let (a, b) = (s.timeline.start, s.timeline.end.max(s.timeline.start));
    let step = ((b - a) as usize / most.max(1) + 1) as i32;
    let frames: Vec<i32> = (a..=b).step_by(step as usize).collect();
    let mut w = World::new(s, tracks, f64::from(a), assets)?;
    let name = |i: Id| s.object(i).map_or("?", |o| o.name.as_str());
    let mut out = vec![];
    for o in s.objects.iter().filter(|o| cam.is_none_or(|c| c == o.id)) {
        let ObjKind::Camera(c) = &o.kind else { continue };
        if c.proj == Proj::Pano || c.ray.is_some() || film.bad.iter().any(|b| b.0 == o.id) {
            continue;
        }
        let own = as_is(c, film.solved.iter().find(|v| v.cam == o.id));
        // what it is about is seen where it was composed for
        let f = f64::from(frame(film, &mut w, o.id, c));
        w.pose(f);
        let named = eye(&w, o.id, &own, tracks, f).map(|e| subject(&w, o.id, c, &e)).filter(|o| !o.is_empty());
        let mut of: Option<Vec<Id>> = named;
        let mut bad: Vec<(String, i32, f64)> = vec![]; // problem, frame, how much
        let mut eyes: Vec<Eye> = vec![];
        let mut ends: Vec<Id> = vec![];
        // only while it is the camera in use, when the film has cuts
        let cuts = &s.timeline.shots;
        let on = |f: i32| cuts.iter().all(|c| c.camera.is_none()) || cuts.iter().any(|c| c.camera == Some(o.id) && (c.start..=c.end).contains(&f));
        let frames: Vec<i32> = frames.iter().copied().filter(|f| on(*f)).collect();
        for &f in &frames {
            w.pose(f64::from(f));
            let Some(e) = eye(&w, o.id, &own, tracks, f64::from(f)) else { continue };
            let of = of.get_or_insert_with(|| subject(&w, o.id, c, &e));
            let who = of.iter().map(|i| name(*i)).collect::<Vec<_>>().join("/");
            if let Some(l) = look(&w, of, c.shot.as_ref(), &e, SPOTS) {
                if l.lost() {
                    bad.push((format!("{who} is not in the picture"), f, 0.0));
                } else {
                    if let (Some(b), true) = (l.blocker, l.visible < 0.5) {
                        bad.push((format!("{} hides {who}", name(b)), f, 1.0 - l.visible));
                    }
                    let near = c.shot.as_ref().is_some_and(|s| s.size >= Size::Closeup);
                    let cut: Vec<_> = l.cut().into_iter().filter(|e| !near && (*e != "bottom" || c.shot.is_none())).collect();
                    if l.beyond.is_some() {
                        bad.push((format!("{who} is beyond the far plane of clip="), f, 0.0));
                    }
                    if l.cut().len() == 4 && !near && !l.inside && !c.shot.as_ref().is_some_and(|s| s.of.is_empty()) {
                        bad.push((format!("{who} is larger than the picture"), f, 0.0));
                    } else if !cut.is_empty() && l.takes().iter().all(|t| *t < 0.97) {
                        bad.push((format!("{who} is cut {}", cut.join(" ")), f, 0.0));
                    }
                }
            }
            // a dozen looks a film are enough for this one
            if eyes.len().is_multiple_of(frames.len().div_ceil(12)) {
                ends = set_ends(&w, of, &e).into_iter().map(|e| e.0).collect();
                ends.sort();
                ends.dedup();
            }
            let lost = bad.last().is_some_and(|b| b.1 == f && b.0.ends_with("is not in the picture"));
            if !ends.is_empty() && !lost {
                bad.push((format!("the set ends in the picture ({})", ends.iter().map(|i| name(*i)).collect::<Vec<_>>().join(", ")), f, 0.0));
            }
            if let Some(p) = eyes.last().filter(|_| on(f - step)) {
                if let Some((_, id)) = w.hit(p.p, e.p, &|_| false) {
                    bad.push((format!("it goes through {}", name(id)), f, 0.0));
                }
                let roll = |e: &Eye| if e.f[2].abs() > 0.95 { None } else { Some(e.r[2].atan2(e.u[2]).to_degrees()) };
                if let (Some(a), Some(b)) = (roll(p), roll(&e)) {
                    let d = (b - a + 540.0).rem_euclid(360.0) - 180.0;
                    if d.abs() > 8.0 * f64::from(step) {
                        bad.push(("the horizon jumps".into(), f, d.abs()));
                    }
                }
            }
            eyes.push(e);
        }
        // a step far longer than those around it
        let steps: Vec<f64> = eyes.windows(2).map(|e| len(sub(e[1].p, e[0].p))).collect();
        for (i, d) in steps.iter().enumerate() {
            let mut near: Vec<f64> = steps[i.saturating_sub(4)..(i + 5).min(steps.len())].to_vec();
            near.sort_by(f64::total_cmp);
            let (usual, far) = (near[near.len() / 2], eyes[i].p.map(f64::abs).iter().fold(1.0, |a: f64, b| a.max(*b)));
            if *d > 4.0 * usual + 0.004 * far && *d > 0.05 && frames[i + 1] - frames[i] <= step {
                bad.push(("it jumps".into(), frames[i + 1], *d));
            }
        }
        // frames that follow each other become one line
        let mut kinds: Vec<&String> = vec![];
        bad.iter().for_each(|b| if !kinds.contains(&&b.0) { kinds.push(&b.0) });
        for k in kinds {
            let mut runs: Vec<[i32; 2]> = vec![];
            let mut most = 0.0f64;
            for (_, f, v) in bad.iter().filter(|b| b.0 == *k) {
                most = most.max(*v);
                match runs.last_mut().filter(|r| f - r[1] <= 2 * step) {
                    Some(r) => r[1] = *f,
                    None => runs.push([*f, *f]),
                }
            }
            let at = runs.iter().take(4).map(|r| if r[0] == r[1] { r[0].to_string() } else { format!("{}..{}", r[0], r[1]) }).collect::<Vec<_>>().join(",");
            let more = if runs.len() > 4 { format!(" +{} more", runs.len() - 4) } else { String::new() };
            let much = match k.as_str() {
                "it jumps" => format!(" ({} m in a frame)", n(most)),
                "the horizon jumps" => format!(" ({}° in a frame)", n(most)),
                k if k.contains(" hides ") => format!(" ({}% at worst)", pct(most)),
                _ => String::new(),
            };
            out.push(format!("{} f{at}{more}: {k}{much}", o.name));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiln_ir::{MeshData, MeshSrc};

    /// The scene with every primitive as a list of corners; `turned`: corners and faces in another order.
    fn scene(body: &str, turned: bool) -> Scene {
        let mut s = kiln_lang::parse(&format!("kiln 1\nscene t\nrender res=1280x720\n{body}")).unwrap();
        for m in &mut s.meshes {
            let MeshSrc::Prim(p) = &m.src else { continue };
            let mut d = crate::prim::build(p);
            if m.name == "wall" {
                // 4 x 3 m, with a window of 1.6 x 1.2 m
                let (x, z) = ([-2.0, -0.8, 0.8, 2.0], [0.0, 1.0, 2.2, 3.0]);
                let p = &mut d.prims[0];
                p.positions = (0..16).map(|i| [x[i % 4], 0.0, z[i / 4]]).collect();
                p.indices = (0..9).filter(|q| *q != 4).flat_map(|q| { let a = q / 3 * 4 + q % 3; [a, a + 1, a + 5, a, a + 5, a + 4] }).collect();
                (p.normals, p.tangents, p.uv0) = (vec![], vec![], vec![]);
            }
            if turned {
                turn(&mut d);
            }
            m.src = MeshSrc::Inline(Box::new(d));
        }
        s
    }
    fn turn(d: &mut MeshData) {
        for p in &mut d.prims {
            let n = p.positions.len() as u32;
            p.positions.reverse();
            p.normals.reverse();
            p.tangents.reverse();
            p.uv0.reverse();
            p.indices = p.indices.as_chunks::<3>().0.iter().rev().flat_map(|t| [t[1], t[2], t[0]].map(|i| n - 1 - i)).collect();
        }
    }
    /// What the line about the camera says of `of`: how much is seen, and what hides it.
    fn said(s: &Scene, of: &str) -> (f64, String) {
        with(s, of, |w, e, of| {
            let l = look(w, &[of], None, e, MORE).unwrap();
            (l.visible, l.blocker.map_or(String::new(), |b| s.object(b).unwrap().name.clone()))
        })
    }
    /// The same for a fine grid of places on it.
    fn counted(s: &Scene, of: &str, grid: &[V]) -> f64 {
        with(s, of, |w, e, of| {
            let half = halves(&e.cam, s.render.res);
            let on = |p: &&V| { let d = sub(**p, e.p); (dot(d, e.r) / half[0]).abs().max((dot(d, e.u) / half[1]).abs()) <= dot(d, e.f) };
            let free = |p: &&V| w.sees(e.p, add(e.p, mul(sub(**p, e.p), 0.998)), &|i| i == of).is_none();
            grid.iter().filter(on).filter(free).count() as f64 / grid.iter().filter(on).count() as f64
        })
    }
    fn with<T>(s: &Scene, of: &str, f: impl Fn(&World<'_>, &Eye, Id) -> T) -> T {
        let w = World::new(s, &[], 1.0, &mut Assets::new(".")).unwrap();
        let id = |n: &str| s.objects.iter().find(|o| o.name == n).unwrap().id;
        let ObjKind::Camera(c) = &s.object(id("C")).unwrap().kind else { panic!() };
        f(&w, &eye(&w, id("C"), c, &[], 1.0).unwrap(), id(of))
    }
    const LAMP: &str = "mesh pole cylinder r=0.02 depth=1.6\nmesh foot cylinder r=0.2 depth=0.3\nmesh hood cone r1=0.3 r2=0.15 depth=0.4\n\
        obj Pole mesh=pole pos=0,0,0.8\nobj Foot mesh=foot pos=0,0,0.15\nobj Hood mesh=hood pos=0,0,1.5\n";

    fn pole() -> Vec<V> {
        let at = |i: usize| { let a = (i % 20) as f64 * std::f64::consts::TAU / 20.0; [0.02 * a.cos(), 0.02 * a.sin(), 1.6 * ((i / 20) as f64 + 0.5) / 100.0] };
        (0..2000).map(at).collect()
    }

    /// A thin pole between the foot and the shade of a lamp, the case that said 22% and then 61% of the same picture.
    #[test]
    fn a_pole_between_foot_and_shade() {
        let mut worst = 0.0f64;
        for cam in ["pos=0.3,-4,1.2 rot=80,0,0 lens=28", "pos=0,-3,0.6 rot=90,0,0 lens=20", "pos=0,-3,2.4 rot=65,0,0 lens=24", "pos=0,-4,1.3 rot=90,0,0 lens=50"] {
            for hood in 0..12 {
                let s = scene(&format!("{}cam C {cam}", LAMP.replace("0,0,1.5", &format!("0,0,{}", 0.7 + 0.07 * hood as f32))), false);
                let (is, (seen, by)) = (counted(&s, "Pole", &pole()), said(&s, "Pole"));
                worst = worst.max((seen - is).abs());
                assert!((0.3..0.9).contains(&is) && (seen - is).abs() <= 0.05, "{cam} {hood}: {seen:.3} of {is:.3}");
                assert_eq!(by, "Hood", "{cam} {hood}");
            }
        }
        println!("pole: at most {worst:.3} off");
    }

    /// A wall with a window, and a post before one half of it: the hole is no part of it.
    #[test]
    fn a_wall_with_a_window() {
        let at = |i: usize| [-2.0 + 4.0 * ((i % 60) as f64 + 0.5) / 60.0, 0.0, 3.0 * ((i / 60) as f64 + 0.5) / 45.0];
        let grid: Vec<V> = (0..2700).map(at).filter(|p| !(p[0].abs() < 0.8 && (1.0..2.2).contains(&p[2]))).collect();
        assert!(grid.len() > 2000);
        let mut worst = 0.0f64;
        let posts = (0..18).flat_map(|i| [0.5, 1.0, 1.6].map(|w| format!("pos={},-2,1.5 scale={w},0.1,4", 0.17 * i as f32 - 1.4)));
        for post in posts.chain((0..9).map(|i| format!("pos=0,-2,{} scale=9,0.1,0.7", 0.25 * i as f32 + 0.4))) {
            let s = scene(&format!("mesh wall plane\nmesh box cube size=1\nobj Wall mesh=wall\nobj Post mesh=box {post}\ncam C pos=0,-8,1.5 rot=90,0,0 lens=35"), false);
            let (is, (seen, by)) = (counted(&s, "Wall", &grid), said(&s, "Wall"));
            worst = worst.max((seen - is).abs());
            assert!(is < 0.95 && (seen - is).abs() <= 0.05, "{post}: {seen:.3} of {is:.3}");
            assert_eq!(by, "Post", "{post}");
        }
        println!("wall: at most {worst:.3} off");
    }

    /// How the corners and faces are numbered is nothing that a picture shows.
    #[test]
    fn the_order_of_corners_does_not_count() {
        for (body, of) in [(LAMP, "Pole"), (LAMP, "Foot"), ("mesh ball sphere r=0.5\nmesh box cube size=0.6\nobj Ball mesh=ball pos=0,0,1\nobj Box mesh=box pos=0.2,-1,1\n", "Ball")] {
            let body = format!("{body}cam C pos=0.3,-4,1.2 rot=85,0,2");
            assert_eq!(said(&scene(&body, false), of), said(&scene(&body, true), of), "{of}");
        }
    }

    /// The nearer thing hides a third, the one behind it nearly all: that one is in the way.
    #[test]
    fn what_hides_the_most_is_named() {
        let body = "mesh box cube size=1\nobj Man mesh=box pos=0,0,0.9 scale=0.5,0.3,1.8\nobj Near mesh=box pos=0,-3,0.4 scale=2,0.1,0.9\n\
            obj Far mesh=box pos=0,-1,0.8 scale=2,0.1,1.5\ncam C pos=0,-6,1 rot=90,0,0";
        let (seen, by) = said(&scene(body, false), "Man");
        assert!(by == "Far" && seen < 0.4, "{by} {seen}");
    }

    /// What is outside the picture is cut, not hidden.
    #[test]
    fn outside_the_picture_is_not_hidden() {
        let body = "mesh box cube size=1\nobj Man mesh=box pos=0,0,0.9 scale=0.5,0.3,1.8\ncam C pos=0,-1.5,1.6 rot=90,0,0 lens=50 focus_obj=Man fstop=8";
        let s = scene(body, false);
        assert_eq!(said(&s, "Man"), (1.0, String::new()));
        let l = report(&s, None, &mut Assets::new(".")).unwrap().join("\n");
        assert!(l.contains("100% seen") && l.contains("cut bottom") && !l.contains("hides"), "{l}");
    }

    /// Of a thing with thin parts each part is looked at along its length, and it still counts for its own area only.
    #[test]
    fn thin_parts_are_looked_at() {
        let s = scene(&format!("{}cam C pos=0,-4,1 rot=90,0,0", LAMP.replace("obj Pole", "obj Lamp\nobj Pole").replace(" pos=", " parent=Lamp pos=")), false);
        with(&s, "Lamp", |w, _, of| {
            let all = w.surface(&[(w.family(&[of]), f64::MIN)]);
            let some = evenly(&all, SPOTS);
            let sum = |v: f64, s: f64| assert!((v - s).abs() < 0.02 * s, "{v} {s}");
            sum(some.iter().map(|s| s.1).sum(), all.iter().map(|s| s.area).sum());
            let on: Vec<f64> = some.iter().filter(|s| s.0[0].hypot(s.0[1]) < 0.021 && s.0[2] < 1.6).map(|s| s.0[2]).collect();
            assert!((3..8).contains(&on.len()) && [0.0, 0.55, 1.05].iter().all(|z| on.iter().any(|p| (*z..z + 0.55).contains(p))), "{on:?}");
            assert!((60..76).contains(&some.len()), "{}", some.len());
        });
    }
}

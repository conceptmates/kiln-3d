//! Where a light lands in the camera view: what it lights and what shades it.

use crate::bvh::{cross, dot, sub, V3};
use crate::camera::CamView;
use crate::geo::{Geo, RayOpts};
use crate::report;
use kiln_ir::{Id, LightKind, ObjKind, Scene};
use std::collections::HashMap;

/// One object the light reaches, see [`Lands::on`].
#[derive(Clone, Debug, PartialEq)]
pub struct LitObj {
    /// Instance index in [`Geo::insts`].
    pub inst: usize,
    /// View samples on the object that the light reaches.
    pub lit: usize,
    /// View samples on the object.
    pub seen: usize,
    /// Centre of the lit samples in the frame, 0..1 from the top left.
    pub uv: [f64; 2],
    /// Mean lit point, world space.
    pub at: V3,
}

/// Light coverage over the camera view, from [`lands`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lands {
    /// View samples that hit geometry.
    pub n: usize,
    /// Of those, reached by the light.
    pub lit: usize,
    /// Samples on faces turned away from the light (their own object is in the way).
    pub away: usize,
    /// Samples outside a spot cone or behind an area light.
    pub outside: usize,
    /// Samples on things that the light's `only=` leaves out.
    pub left_out: usize,
    /// Lit objects, most lit samples first.
    pub on: Vec<LitObj>,
    /// Shadow casters `(instance, samples they shade)`, most first.
    pub by: Vec<(usize, usize)>,
}

fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt().max(1e-12);
    [a[0] / l, a[1] / l, a[2] / l]
}

fn along(p: V3, d: V3, t: f32) -> V3 {
    [p[0] + d[0] * t, p[1] + d[1] * t, p[2] + d[2] * t]
}

/// Cast a grid of camera rays `w` wide (rows follow the frame aspect) and, from every hit, a
/// shadow ray toward light object `light`. A sun shines along its aim; a spot only inside its
/// cone; an area light only into the half-space it faces. See-through materials and objects
/// with `shadow=off` cast no shadow. `None` when `light` is not a placed light.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj Floor mesh=box pos=0,0,-0.5 scale=10,10,1\nobj Box mesh=box pos=0,0,0.5\nlight Sun sun pos=0,0,10 rot=-30,0,0\ncam C lens=35 pos=0,-8,3 rot=75,0,0\n").unwrap();
/// let a = kiln_oracle::Anim::default();
/// let g = kiln_oracle::Geo::build(&s, &a, &mut kiln_oracle::MeshCache::new("."), 0);
/// let cam = kiln_oracle::CamView::active(&s, &a, &g.world, 0).unwrap();
/// let sun = s.objects.iter().find(|o| o.name == "Sun").unwrap().id;
/// let r = kiln_oracle::lands(&s, &g, &cam, sun, 48).unwrap();
/// assert!(r.lit * 2 > r.n, "{r:?}"); // most of the view is in sun
/// assert_eq!(g.insts[r.on[0].inst].name, "Floor");
/// assert_eq!(g.insts[r.by[0].0].name, "Box"); // the box shades the floor
/// assert!(r.away > 0); // the box's far side
/// // the same light with shadow=off: nothing shades, and what looks away stays dark
/// let mut t = s.clone();
/// if let kiln_ir::ObjKind::Light(l) = &mut t.objects[2].kind { l.shadow = false; }
/// let q = kiln_oracle::lands(&t, &g, &cam, sun, 48).unwrap();
/// assert!(q.by.is_empty() && q.lit > r.lit, "{q:?}");
/// assert!(q.away > 0 && q.lit + q.away == q.n, "{q:?}");
/// // `only=` the box: the floor gets nothing
/// let b = s.objects.iter().find(|o| o.name == "Box").unwrap().id;
/// if let kiln_ir::ObjKind::Light(l) = &mut t.objects[2].kind { (l.shadow, l.only) = (true, vec![b]); }
/// let q = kiln_oracle::lands(&t, &g, &cam, sun, 48).unwrap();
/// assert!(q.on.len() == 1 && g.insts[q.on[0].inst].name == "Box" && q.left_out > q.lit, "{q:?}");
/// ```
pub fn lands(s: &Scene, geo: &Geo, cam: &CamView, light: Id, w: usize) -> Option<Lands> {
    let ObjKind::Light(l) = &s.object(light)?.kind else {
        return None;
    };
    let m = geo.world.get(&light)?;
    let casts: Vec<bool> = geo
        .insts
        .iter()
        .map(|i| l.shadow && s.object(i.id).is_none_or(|o| o.shadow))
        .collect();
    let w = w.max(2);
    let h = ((w as f64 * cam.res[1] as f64 / cam.res[0].max(1) as f64).round() as usize).max(2);
    let aim = norm([-m[0][2] as f32, -m[1][2] as f32, -m[2][2] as f32]);
    let pos = [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32];
    let opts = RayOpts {
        opaque_only: true,
        ..Default::default()
    };
    let eye = RayOpts { seen_only: true, ..opts };
    let only = s.lit_only().into_iter().find(|(i, _)| *i == light).map(|(_, on)| on);
    let cos_cone = (l.cone as f64 * 0.5).cos() as f32;
    let mut r = Lands::default();
    // per instance: lit, seen, sum uv, sum point
    let mut on: HashMap<usize, (usize, usize, [f64; 2], [f64; 3])> = HashMap::new();
    let mut by: HashMap<usize, usize> = HashMap::new();
    for j in 0..h {
        for i in 0..w {
            let (u, v) = ((i as f64 + 0.5) / w as f64, (j as f64 + 0.5) / h as f64);
            let (o, d) = cam.ray_in(u, v);
            let d = norm(d);
            let Some((k, t)) = geo.ray(o, d, 1e5, eye) else {
                continue;
            };
            let p = along(o, d, t);
            r.n += 1;
            on.entry(k).or_default().1 += 1;
            if only.as_ref().is_some_and(|v| !v.contains(&geo.insts[k].id)) {
                r.left_out += 1;
                continue;
            }
            let (to, tmax) = if l.kind == LightKind::Sun {
                ([-aim[0], -aim[1], -aim[2]], 1e5)
            } else {
                let q = sub(pos, p);
                let dist = dot(q, q).sqrt();
                let to = norm(q);
                let c = -dot(to, aim);
                let out = match l.kind {
                    LightKind::Spot => c < cos_cone,
                    LightKind::Area => c <= 0.0,
                    _ => false,
                };
                if out {
                    r.outside += 1;
                    continue;
                }
                (to, dist)
            };
            // a light without shadow passes through everything, but lights only what faces it
            if !l.shadow && faces_away(geo, cam, k, (o, d, p), (u, v), (0.25 / w as f64, 0.25 / h as f64), to) {
                r.away += 1;
                continue;
            }
            let eps = (t * 1e-4).max(1e-3);
            // first shadow caster toward the light (shadow=off objects let it through)
            let (mut q, mut left) = (along(p, to, eps), tmax - eps);
            let hit = loop {
                match geo.ray(q, to, left, opts) {
                    Some((b, tb)) if !casts[b] && left > tb + eps => {
                        q = along(q, to, tb + eps);
                        left -= tb + eps;
                    }
                    Some((b, _)) if !casts[b] => break None,
                    x => break x,
                }
            };
            match hit {
                Some((b, _)) if b == k => r.away += 1,
                Some((b, _)) => *by.entry(b).or_default() += 1,
                None => {
                    r.lit += 1;
                    let e = on.get_mut(&k).unwrap();
                    e.0 += 1;
                    e.2 = [e.2[0] + u, e.2[1] + v];
                    for (a, b) in e.3.iter_mut().zip(p) {
                        *a += b as f64;
                    }
                }
            }
        }
    }
    r.on = on
        .into_iter()
        .filter(|(_, e)| e.0 > 0)
        .map(|(inst, (lit, seen, uv, at))| {
            let n = lit as f64;
            LitObj {
                inst,
                lit,
                seen,
                uv: [uv[0] / n, uv[1] / n],
                at: [(at[0] / n) as f32, (at[1] / n) as f32, (at[2] / n) as f32],
            }
        })
        .collect();
    r.on.sort_by(|a, b| b.lit.cmp(&a.lit).then(a.inst.cmp(&b.inst)));
    r.by = by.into_iter().collect();
    r.by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Some(r)
}

/// `lands ...` text for [`Lands`]: share of the view lit, the 3 most lit objects (share of each
/// object lit, centre in the frame %, world point), what shades the rest (casters of at least 1%
/// of the view, faces turned away, outside a spot or area beam).
///
/// ```
/// let r = kiln_oracle::Lands { n: 100, lit: 40, away: 10, outside: 0, left_out: 0, by: vec![(1, 50)],
///     on: vec![kiln_oracle::LitObj { inst: 0, lit: 40, seen: 60, uv: [0.5, 0.75], at: [1.0, 2.0, 0.0] }] };
/// let t = kiln_oracle::lands_text(&r, &|i| ["Table", "Outside"][i].to_string());
/// assert_eq!(t, "lands: 40% of view lit; on Table 67% c=50,75 at 1,2,0; shaded by Outside 50%, facing away 10%");
/// ```
pub fn lands_text(r: &Lands, name: &dyn Fn(usize) -> String) -> String {
    let pct = |k: usize| (100.0 * k as f64 / r.n.max(1) as f64).round();
    if r.n == 0 {
        return "lands: nothing in view".into();
    }
    let mut t = format!("lands: {}% of view lit", pct(r.lit));
    if !r.on.is_empty() {
        let on: Vec<String> =
            r.on.iter()
                .take(3)
                .map(|o| {
                    format!(
                        "{} {}% c={},{} at {}",
                        name(o.inst),
                        (100.0 * o.lit as f64 / o.seen.max(1) as f64).round(),
                        (o.uv[0] * 100.0).round(),
                        (o.uv[1] * 100.0).round(),
                        report::v3(o.at)
                    )
                })
                .collect();
        t += &format!("; on {}", on.join(", "));
    }
    let mut sh: Vec<String> =
        r.by.iter()
            .filter(|(_, k)| pct(*k) >= 1.0)
            .take(3)
            .map(|(b, k)| format!("{} {}%", name(*b), pct(*k)))
            .collect();
    if pct(r.away) >= 1.0 {
        sh.push(format!("facing away {}%", pct(r.away)));
    }
    if pct(r.outside) >= 1.0 {
        sh.push(format!("outside its beam {}%", pct(r.outside)));
    }
    if pct(r.left_out) >= 1.0 {
        sh.push(format!("left out by only= {}%", pct(r.left_out)));
    }
    if !sh.is_empty() {
        t += &format!("; shaded by {}", sh.join(", "));
    }
    t
}

/// Whether the surface seen at `p` (instance `k`, picture place `at`) looks away from `to`: its slope from two rays a
/// quarter of a sample aside.
fn faces_away(geo: &Geo, cam: &CamView, k: usize, (_, d, p): (V3, V3, V3), at: (f64, f64), step: (f64, f64), to: V3) -> bool {
    let opts = RayOpts { opaque_only: true, ..Default::default() };
    let side = |u: f64, v: f64| {
        let (o, d) = cam.ray(u, v);
        let d = norm(d);
        geo.ray(o, d, 1e5, opts).filter(|h| h.0 == k).map(|h| sub(along(o, d, h.1), p))
    };
    let (Some(a), Some(b)) = (side(at.0 + step.0, at.1), side(at.0, at.1 + step.1)) else {
        return false;
    };
    let n = cross(a, b);
    // towards the camera
    dot(n, to) * -dot(n, d).signum() < 0.0
}

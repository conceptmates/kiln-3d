//! The f-stop and the focus Kiln works out for a camera (`blur= sharp=`, or what its shot stands for): the subject is
//! sharp from front to back, and what lies behind it as soft as asked.
use crate::shots::{add, bounds, dot, halves, len, mul, sub, World, V};
use kiln_ir::{math, moves::MoveKind, shot::*, Camera, Dof, Id, Interp, ObjKind, Prop, Scene, Track};

/// What counts as sharp: a point blurred over less than this part of the picture's width.
pub(crate) const SHARP: f64 = 0.002;

/// What was worked out for one camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Work {
    /// `None`: the camera has its own.
    pub fstop: Option<f64>,
    /// Metres along the view; `None`: the camera has its own.
    pub focus: Option<f64>,
    /// The point it focuses on, in the axes of an object: it stays sharp when either of them moves.
    pub on: Option<(Id, V)>,
}

/// Width of the blur of a point `z` metres away as a part of the picture's width; `half`: half the view's width at 1 m.
pub(crate) fn blur_width(lens_mm: f64, fstop: f64, half: f64, focus: f64, z: f64) -> f64 {
    lens_mm * 1e-3 / fstop.max(1e-3) * (1.0 / focus.max(1e-4) - 1.0 / z.max(1e-4)).abs() / (2.0 * half)
}

/// The nearest and the farthest distance that are sharp.
pub(crate) fn sharp_range(lens_mm: f64, fstop: f64, half: f64, focus: f64) -> [f64; 2] {
    let q = SHARP * 2.0 * half * fstop.max(1e-3) / (lens_mm * 1e-3);
    let k = 1.0 / focus.max(1e-4);
    [1.0 / (k + q), if k > q { 1.0 / (k - q) } else { f64::INFINITY }]
}

/// Eyes, face or head of `id` by their names, a joint of its rig or a part of it: the best kind there is.
pub(crate) fn eyes(w: &World<'_>, id: Id) -> Vec<(Id, V)> {
    let rigs: Vec<Id> = w.s.objects.iter().filter(|o| w.under(o.id, id)).filter_map(|o| match &o.kind {
        ObjKind::Mesh(m) => m.skin,
        _ => None,
    }).collect();
    let joints: Vec<Id> = w.s.skins.iter().filter(|k| rigs.contains(&k.id)).flat_map(|k| k.joints.iter().copied()).collect();
    let mine: Vec<_> = w.s.objects.iter().filter(|o| w.under(o.id, id) || joints.contains(&o.id)).collect();
    let not = ["brow", "lid", "lash", "glass", "gear", "band", "hair", "phone", "light", "end"];
    for kind in ["eye", "pupil", "face", "head"] {
        let found: Vec<(Id, V)> = mine
            .iter()
            .filter(|o| {
                let n = o.name.to_lowercase();
                n.contains(kind) && !not.iter().any(|x| n.contains(x)) && (o.id != id || kind != "head")
            })
            .filter_map(|o| {
                let p = w.points_of(o.id);
                if !p.is_empty() {
                    let (lo, hi) = bounds(p);
                    return Some((o.id, mul(add(lo, hi), 0.5)));
                }
                w.at.get(&o.id).map(|m| (o.id, [m[0][3], m[1][3], m[2][3]]))
            })
            .collect();
        if !found.is_empty() {
            return found;
        }
    }
    vec![]
}

/// What the camera `id` (`c`, standing at `pos`, turned by `quat`) needs to show `of` sharp; `None`: nothing is left to Kiln.
pub(crate) fn work(w: &World<'_>, c: &Camera, of: &[Id], pos: V, quat: math::Quat) -> Option<Work> {
    let amount = c.works_out();
    let own = c.dof.as_ref();
    let own_stop = own.map(|d| f64::from(d.fstop)).filter(|f| *f > 0.0);
    if amount.is_none() && own_stop.is_none() {
        return None;
    }
    let m = math::quat_to_mat3(quat);
    let axis = |k: usize| -> V { [m[0][k], m[1][k], m[2][k]] };
    let (r, u, f) = (axis(0), axis(1), mul(axis(2), -1.0));
    let (half, lens) = (halves(c, w.s.render.res), f64::from(c.lens));
    let deep = |p: V| dot(sub(p, pos), f);
    let alone = matches!(c.sharp, Some(Sharp::On(_)));
    let of: Vec<Id> = match c.sharp {
        Some(Sharp::On(o)) => vec![o],
        _ => of.to_vec(),
    };
    let shown = c.shot.as_ref().filter(|s| !alone && s.recipe != Some(Recipe::Pov)).and_then(|s| crate::shots::want(w, s));
    let points: Vec<V> = match shown {
        Some(p) => p.points,
        None => of.iter().flat_map(|o| w.cloud(*o)).collect(),
    };
    // the part of it that is in the picture
    let inside = |p: &V| {
        let (d, z) = (sub(*p, pos), deep(*p));
        z > 1e-3 && dot(d, r).abs() <= z * half[0] && dot(d, u).abs() <= z * half[1]
    };
    let seen: Vec<V> = points.iter().filter(|p| inside(p)).copied().collect();
    let (near, far) = seen.iter().map(|p| deep(*p)).fold((f64::MAX, f64::MIN), |(a, b), z| (a.min(z), b.max(z)));
    let some = !seen.is_empty();

    // where the focus lies
    let mut on = None;
    let set = own.map(|d| f64::from(d.focus)).filter(|v| *v > 0.0 && !alone);
    let focus = if let Some(o) = own.and_then(|d| d.focus_obj).filter(|_| !alone) {
        w.at.get(&o).map_or(10.0, |m| deep([m[0][3], m[1][3], m[2][3]]).max(1e-3))
    } else if let Some(Sharp::At(v)) = c.sharp {
        f64::from(v)
    } else if let Some(v) = set {
        v
    } else if some {
        let eye = of.iter().flat_map(|o| eyes(w, *o)).filter(|e| !alone && inside(&e.1)).min_by(|a, b| deep(a.1).total_cmp(&deep(b.1)));
        let (lo, hi) = bounds(&seen);
        let tall = hi[2] - lo[2];
        // both ends equally sharp
        let mut z = 2.0 * near * far / (near + far);
        let mut mark = of.first().map(|o| (*o, mul(add(lo, hi), 0.5)));
        if let Some((id, p)) = eye {
            (z, mark) = (deep(p).max(near), Some((id, p)));
        } else if of.iter().any(|o| w.stands(*o)) && !alone {
            // no eyes by name: the front of the upper part
            let head: Vec<f64> = seen.iter().filter(|p| p[2] > hi[2] - 0.3 * tall).map(|p| deep(*p)).collect();
            let (a, b) = head.iter().fold((f64::MAX, f64::MIN), |(a, b), z| (a.min(*z), b.max(*z)));
            z = a + 0.25 * (b - a);
        }
        on = mark.and_then(|(id, p)| {
            let back = math::mat4_affine_inverse(w.at.get(&id)?)?;
            Some((id, math::mat4_point(&back, add(p, mul(f, z - deep(p))))))
        });
        z
    } else {
        10.0
    };
    let fixed = set.is_some() || (!alone && own.is_some_and(|d| d.focus_obj.is_some()));
    let fstop = amount.map(|b| {
        // the widest opening that keeps the subject sharp
        let ends = if some && !matches!(c.sharp, Some(Sharp::At(_))) { vec![near, far] } else { vec![] };
        let k = 2.0 * half[0];
        let most = ends.iter().map(|z| SHARP * k / (1.0 / focus - 1.0 / z).abs().max(1e-9)).fold(f64::INFINITY, f64::min);
        let gap = (1.0 / focus - 1.0 / behind(w, &of, [pos, r, u, f], half, focus.max(if some { far } else { focus }))).max(1e-9);
        let open = (b.width() * k / gap).min(most).max(1e-9);
        let n = (lens * 1e-3 / open).clamp(1.2, 64.0);
        // rounded to the smaller opening, as the numbers on a lens
        if n < 9.95 { (n * 10.0 - 1e-6).ceil() / 10.0 } else { (n - 1e-6).ceil() }
    });
    Some(Work { fstop, focus: (!fixed).then_some(focus), on })
}

/// How far away what lies behind the subject is: the middle of what the picture shows beyond `far`.
pub(crate) fn behind(w: &World<'_>, of: &[Id], [pos, r, u, f]: [V; 4], half: [f64; 2], far: f64) -> f64 {
    let own = w.of(of);
    let mut all = vec![];
    for i in 0..12 {
        for j in 0..8 {
            let at = |k: usize, n: f64| 2.0 * (k as f64 + 0.5) / n - 1.0;
            let d = add(f, add(mul(r, at(i, 12.0) * half[0]), mul(u, at(j, 8.0) * half[1])));
            let z = w.sees(pos, add(pos, mul(d, 1e4)), &own).map_or(f64::INFINITY, |h| h.0 * 1e4);
            if z > far * 1.02 {
                all.push(z);
            }
        }
    }
    all.sort_by(f64::total_cmp);
    all.get(all.len() / 2).copied().unwrap_or(f64::INFINITY)
}

/// Write `v` into the camera, which has nothing left to work out then.
pub(crate) fn set(c: &mut Camera, v: Option<Work>) {
    if let Some(v) = v {
        let d = c.dof.get_or_insert(Dof { fstop: 0.0, focus: 0.0, ..Dof::default() });
        d.fstop = v.fstop.map_or(d.fstop, |f| f as f32);
        if let Some(f) = v.focus {
            (d.focus, d.focus_obj) = (f as f32, None);
        }
    } else if c.dof.as_ref().is_some_and(|d| d.fstop <= 0.0) {
        c.dof = None;
    }
    (c.blur, c.sharp) = (None, None);
}

/// Focus keys for the cameras in `on` whose distance to their point changes (`s`: with its cameras in place).
pub(crate) fn keys(s: &Scene, on: &[(Id, Id, V)], tracks: &[Track]) -> Vec<Track> {
    let fps = s.timeline.fps;
    let sample = |t: &Track, f: f32| crate::extras::sample_at(t, f, fps);
    let h = kiln_phys::setup::Hier::new(s, tracks, &sample);
    let times: Vec<f32> = (s.timeline.start..=s.timeline.end.max(s.timeline.start)).map(|f| f as f32).collect();
    let mut out = vec![];
    for (cam, obj, at) in on {
        let pulls = |o: &kiln_ir::Object| o.moves.iter().any(|m| matches!(m.kind, MoveKind::Focus | MoveKind::Dollyzoom));
        if s.object(*cam).is_none_or(pulls) || tracks.iter().any(|t| t.target == *cam && t.prop == Prop::Focus) {
            continue;
        }
        let far = |f: f32| {
            let [c, o] = [cam, obj].map(|i| h.world(*i, f64::from(f), &|_| None));
            let z = [c[0][2], c[1][2], c[2][2]];
            let d = sub(math::mat4_point(&o, *at), [c[0][3], c[1][3], c[2][3]]);
            (-dot(d, z) / len(z).max(1e-9)).max(1e-3) as f32
        };
        let values: Vec<f32> = times.iter().map(|f| far(*f)).collect();
        let (lo, hi) = values.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        if hi - lo > 1e-3 * hi {
            out.push(Track { target: *cam, prop: Prop::Focus, interp: Interp::Linear, times: times.clone(), values });
        }
    }
    out
}

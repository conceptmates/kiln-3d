//! What each lamp gives a thing: one meter for the reports (`inspect what=light`, the lines about faint lamps) and for the tool
//! that sets lamps by their roles (`add lights=main,soft,edge`).
//!
//! Measured in W/m² on a small surface in the middle of the thing, turned to the lamp, times the luminance of the colour. Sky,
//! bounced light and beams through glass are not in it.
use crate::pattern::{along, at, digits, dot, far, num, sub, Now, P};
use kiln_ir::math::Mat4;
use kiln_ir::{AreaShape, Id, Light, LightKind, ObjKind, Prop, Scene};
use kiln_oracle::{Aabb, Geo, RayOpts};
use std::f64::consts::PI;

fn unit(a: P) -> P {
    let n = dot(a, a).sqrt().max(1e-12);
    a.map(|x| x / n)
}
fn col(m: &Mat4, k: usize) -> P {
    [m[0][k], m[1][k], m[2][k]]
}
/// What the eye makes of a linear colour.
fn luminance(c: [f32; 3]) -> f64 {
    f64::from(0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2])
}
/// 0 at the edge of a soft lamp, 1 from `f` inwards.
fn edge(from_edge: f64, f: f64) -> f64 {
    let t = (from_edge / f).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The honeycomb grid of `spread` (a full angle) towards an angle with the cosine `c`, against no grid: Blender Cycles' formula
/// (kernel/light/area.h, Apache-2.0, Blender Foundation).
fn grid(spread: f64, c: f64) -> f64 {
    if spread >= PI - 1e-4 {
        return 1.0;
    }
    let h = 0.5 * spread.max(0.01);
    let norm = if h > 0.05 { 1.0 / (h.tan() - h) } else { 3.0 / (h * h * h) };
    let c = c.clamp(1e-4, 1.0);
    ((h.tan() - (1.0 - c * c).max(0.0).sqrt() / c) * norm).max(0.0)
}

/// Both sides of an area lamp in metres, as it stands in the world, and whether it is round (an ellipse is drawn as a disk of
/// its width).
fn sides(l: &Light, m: &Mat4) -> ([f64; 2], bool) {
    let long = |k: usize| dot(col(m, k), col(m, k)).sqrt();
    let s = l.size.map(|x| f64::from(x).max(1e-3));
    match l.shape {
        AreaShape::Rectangle => ([s[0] * long(0), s[1] * long(1)], false),
        AreaShape::Square => ([s[0] * long(0), s[0] * long(1)], false),
        AreaShape::Disk | AreaShape::Ellipse => ([s[0] * long(0); 2], true),
    }
}

/// The light of a lamp at `m` on a small surface at `p` that faces it, with nothing between them.
///
/// ```
/// use kiln_ir::*;
/// let mut m = math::IDENTITY; // 2 m above, looking down
/// m[2][3] = 2.0;
/// let mut l = Light::new(LightKind::Point);
/// (l.power, l.radius) = (100.0, 0.0);
/// let e = kiln_mcp::meter::level(&l, &m, [0.0; 3]);
/// assert!((e - 100.0 / (16.0 * std::f64::consts::PI)).abs() < 1e-6);
/// ```
pub fn level(l: &Light, m: &Mat4, p: P) -> f64 {
    let (pos, ax) = (at(m), unit(col(m, 2)).map(|x| -x));
    let d2 = dot(sub(p, pos), sub(p, pos)).max(1e-6);
    let watts = f64::from(l.power);
    luminance(l.rgb())
        * match l.kind {
            LightKind::Sun => watts / f64::from(kiln_ir::LUX_PER_W_M2),
            LightKind::Point => watts / (4.0 * PI * d2),
            LightKind::Spot => {
                let (c, rim) = (dot(unit(sub(p, pos)), ax), (0.5 * f64::from(l.cone)).cos());
                let t = ((c - rim) / ((1.0 - rim) * f64::from(l.blend)).max(1e-5)).clamp(0.0, 1.0);
                watts / (4.0 * PI * d2) * t * t * (3.0 - 2.0 * t)
            }
            LightKind::Area => area(l, m, p, (pos, ax)) * watts,
        }
}

/// A watt of an area lamp: the sum over 16 x 16 points of the part whose beam reaches `p`.
fn area(l: &Light, m: &Mat4, p: P, (pos, ax): (P, P)) -> f64 {
    const N: usize = 16;
    let (side, round) = sides(l, m);
    let (h, x, y) = (side.map(|s| 0.5 * s), unit(col(m, 0)), unit(col(m, 1)));
    let v = sub(p, pos);
    let (deep, c) = (dot(v, ax), [dot(v, x), dot(v, y)]);
    if deep <= 0.0 {
        return 0.0;
    }
    let spread = f64::from(l.spread);
    let reach = if spread >= PI - 1e-4 { f64::INFINITY } else { deep * (0.5 * spread.max(0.01)).tan() };
    // the part: a rectangle, or a disk that may stand out over the lamp
    let mut lo = [0.0; 2];
    let mut len = [0.0; 2];
    let (mut ring, mut mid) = (h[0], [0.0; 2]);
    if round {
        if reach < h[0] {
            (ring, mid) = (reach, c);
        }
    } else {
        for k in 0..2 {
            lo[k] = (c[k] - reach).max(-h[k]);
            len[k] = (c[k] + reach).min(h[k]) - lo[k];
        }
        if len[0] <= 0.0 || len[1] <= 0.0 {
            return 0.0;
        }
    }
    let f = f64::from(l.soft).clamp(0.0, 0.98);
    let face = unit(sub(pos, p));
    let mut sum = 0.0;
    for i in 0..N {
        for j in 0..N {
            let (a, b) = ((i as f64 + 0.5) / N as f64, (j as f64 + 0.5) / N as f64);
            let q = if round {
                let (r, w) = (ring * a.sqrt(), 2.0 * PI * b);
                [mid[0] + r * w.cos(), mid[1] + r * w.sin()]
            } else {
                [lo[0] + len[0] * a, lo[1] + len[1] * b]
            };
            let out = q[0].hypot(q[1]) / h[0];
            if round && out > 1.0 {
                continue;
            }
            let to = sub(along(along(pos, x, q[0]), y, q[1]), p);
            let d2 = dot(to, to).max(1e-9);
            let (lamp, here) = (-dot(to, ax) / d2.sqrt(), dot(to, face) / d2.sqrt());
            let soft = if f <= 1e-4 {
                1.0
            } else if round {
                edge(1.0 - out, f) / (1.0 - f + 0.3 * f * f).max(0.05)
            } else {
                edge(1.0 - (q[0] / h[0]).abs(), f) * edge(1.0 - (q[1] / h[1]).abs(), f) / (1.0 - 0.5 * f).powi(2)
            };
            sum += grid(spread, lamp) * soft * lamp.max(0.0) * here.max(0.0) / d2;
        }
    }
    let (all, part) = if round { (h[0] * h[0], ring * ring) } else { (side[0] * side[1], len[0] * len[1]) };
    sum / (N * N) as f64 * part / (PI * all)
}

/// The thing the light is measured at: with its children, or several things.
#[derive(Clone, Debug)]
pub struct Target {
    pub name: String,
    /// Its places in [`Geo::insts`].
    pub insts: Vec<usize>,
    pub bb: Aabb,
}

impl Target {
    /// The box round `ids` and what hangs on them; `None` when there is nothing to see of them.
    pub fn new(s: &Scene, geo: &Geo, ids: &[Id]) -> Option<Target> {
        let on = |id: Id| {
            let mut at = Some(id);
            for _ in 0..64 {
                let Some(i) = at else { return false };
                if ids.contains(&i) {
                    return true;
                }
                at = s.object(i).and_then(|o| o.parent);
            }
            false
        };
        let mut t = Target { name: String::new(), insts: vec![], bb: Aabb::EMPTY };
        for (k, i) in geo.insts.iter().enumerate() {
            if !i.unseen && !i.bb.is_empty() && on(i.id) {
                t.bb.grow(i.bb.min);
                t.bb.grow(i.bb.max);
                t.insts.push(k);
            }
        }
        let names: Vec<&str> = ids.iter().filter_map(|i| Some(s.object(*i)?.name.as_str())).collect();
        t.name = match names.as_slice() {
            [a, b, more @ ..] if !more.is_empty() => format!("{a}, {b} +{}", more.len()),
            v => v.join(", "),
        };
        (!t.insts.is_empty()).then_some(t)
    }
    pub fn mid(&self) -> P {
        self.bb.center().map(f64::from)
    }
    /// Half the diagonal of the box.
    pub fn radius(&self) -> f64 {
        let s = self.bb.size().map(f64::from);
        0.5 * dot(s, s).sqrt()
    }
}

/// One lamp as it stands at a frame, and what it gives a [`Target`].
#[derive(Clone, Debug)]
pub struct Read {
    pub id: Id,
    pub name: String,
    pub light: Light,
    pub m: Mat4,
    pub shown: bool,
    /// Its `only=` names other things.
    pub left_out: bool,
    /// W/m² with nothing in the way ([`level`]).
    pub level: f64,
    /// How much of that is stopped, 0 to 1, and by what most.
    pub stopped: f64,
    pub by: Option<usize>,
    /// Degrees round the thing from the camera (+ is the picture's right) and above it.
    pub side: f64,
    pub up: f64,
    /// How wide the thing sees the lamp, degrees.
    pub wide: f64,
}

/// The lamp `id` with the values its keys have at `frame`; false when it is hidden then.
pub fn keyed(s: &Scene, anim: &kiln_oracle::Anim, id: Id, frame: f32) -> Option<(Light, bool)> {
    let o = s.object(id)?;
    let ObjKind::Light(l) = &o.kind else { return None };
    let (mut l, mut shown) = (l.clone(), o.visible);
    for t in anim.tracks.get(&id).into_iter().flatten() {
        let v = kiln_io::extras::sample(t, frame);
        if t.prop == Prop::Vis {
            shown = o.shown(v.first().copied());
        } else {
            l.set(t.prop, &v);
        }
    }
    Some((l, shown))
}

/// The horizontal direction round `mid` that side=0 is: to the camera, or to -Y when it stands right above or there is none.
pub fn front(mid: P, cam: Option<P>) -> f64 {
    let v = cam.map_or([0.0; 3], |c| sub(c, mid));
    if v[0].hypot(v[1]) < 0.05 * v[2].abs().max(1e-6) {
        return -0.5 * PI;
    }
    v[1].atan2(v[0])
}

fn turn(a: f64) -> f64 {
    let d = (a.to_degrees() + 180.0).rem_euclid(360.0) - 180.0;
    if d <= -179.5 { 180.0 } else { d }
}

/// Every lamp of the scene at the frame of `n`, measured at `t`.
pub fn read(n: &Now, t: &Target) -> Vec<Read> {
    let mid = t.mid();
    let ahead = front(mid, n.cam.map(|c| c.pos().map(f64::from)));
    let mut out = vec![];
    let only = n.low.lit_only();
    let left_out = |id: Id| only.iter().any(|(i, on)| *i == id && !t.insts.iter().any(|&k| on.contains(&n.geo.insts[k].id)));
    for o in &n.low.objects {
        let (Some((light, shown)), Some(m)) = (keyed(n.low, n.anim, o.id, n.geo.frame as f32), n.geo.world.get(&o.id)) else {
            continue;
        };
        let sun = light.kind == LightKind::Sun;
        let to = if sun { unit(col(m, 2)) } else { sub(at(m), mid) };
        let d = dot(to, to).sqrt().max(1e-6);
        let wide = match light.kind {
            LightKind::Sun => f64::from(light.angle).to_degrees(),
            LightKind::Area => {
                let w = sides(&light, m).0;
                2.0 * (0.5 * w[0].max(w[1]) / d).atan().to_degrees()
            }
            _ => 2.0 * (f64::from(light.radius) / d).atan().to_degrees(),
        };
        let mut r = Read {
            id: o.id,
            name: o.name.clone(),
            level: if left_out(o.id) { 0.0 } else { level(kiln_io::daylight::shines(n.low, &light, m).as_ref().unwrap_or(&light), m, mid) },
            left_out: left_out(o.id),
            shown,
            stopped: 0.0,
            by: None,
            side: turn(to[1].atan2(to[0]) - ahead),
            up: (to[2] / d).clamp(-1.0, 1.0).asin().to_degrees(),
            wide,
            light,
            m: *m,
        };
        if r.shown && r.level > 0.0 {
            (r.stopped, r.by) = stopped(n, &r, t);
        }
        out.push(r);
    }
    out
}

/// The share of 27 rays, from all over the box of the thing to all over the lamp, that something stops, and what stops most.
/// The thing itself, clear things and those without a shadow stop none.
fn stopped(n: &Now, r: &Read, t: &Target) -> (f64, Option<usize>) {
    if !r.light.shadow {
        return (0.0, None);
    }
    let passes = |k: usize| t.insts.contains(&k) || n.low.object(n.geo.insts[k].id).is_some_and(|o| !o.shadow);
    let (lo, size) = (t.bb.min.map(f64::from), t.bb.size().map(f64::from));
    let half = if r.light.kind == LightKind::Area { sides(&r.light, &r.m).0.map(|s| 0.5 * s) } else { [0.0; 2] };
    let (x, y) = (unit(col(&r.m, 0)), unit(col(&r.m, 1)));
    let mut by: Vec<(usize, usize)> = vec![];
    let mut hits = 0;
    for i in 0..27usize {
        let g = [i % 3, i / 3 % 3, i / 9];
        let p: P = std::array::from_fn(|k| lo[k] + size[k] * (g[k] as f64 + 0.5) / 3.0);
        // a square of three by three, not on the ray's own row and column
        let e = [(g[0] + g[2]) % 3, (g[1] + 2 * g[2]) % 3].map(|k| (k as f64 - 1.0) * 0.6);
        let (to, d) = if r.light.kind == LightKind::Sun {
            (unit(col(&r.m, 2)), 1e5)
        } else {
            let q = along(along(at(&r.m), x, e[0] * half[0]), y, e[1] * half[1]);
            (unit(sub(q, p)), far(q, p))
        };
        if let Some(k) = first(n.geo, p, to, d, &passes) {
            hits += 1;
            match by.iter_mut().find(|b| b.0 == k) {
                Some(b) => b.1 += 1,
                None => by.push((k, 1)),
            }
        }
    }
    (f64::from(hits) / 27.0, by.into_iter().max_by_key(|b| b.1).map(|b| b.0))
}

/// The first thing on the way that `passes` does not let through.
pub(crate) fn first(geo: &Geo, p: P, to: P, d: f64, passes: &dyn Fn(usize) -> bool) -> Option<usize> {
    let opts = RayOpts { opaque_only: true, ..Default::default() };
    let step = (d.min(1e3) * 1e-5).max(1e-5);
    let mut done = step;
    for _ in 0..256 {
        if done >= d - step {
            return None;
        }
        let (k, t) = geo.ray(along(p, to, done).map(|x| x as f32), to.map(|x| x as f32), (d - done - step) as f32, opts)?;
        if !passes(k) {
            return Some(k);
        }
        done += f64::from(t) + step;
    }
    None
}

impl Read {
    /// What arrives.
    pub fn got(&self) -> f64 {
        if self.shown { self.level * (1.0 - self.stopped) } else { 0.0 }
    }
    /// Is it there for the thing? Its beam points at it, or for a bulb, nothing else that stands is nearer.
    fn aimed(&self, geo: &Geo, t: &Target) -> bool {
        let to = sub(t.mid(), at(&self.m));
        match self.light.kind {
            LightKind::Point => {
                let p = at(&self.m);
                let gap = |i: &kiln_oracle::Inst| {
                    let out: P = std::array::from_fn(|k| (f64::from(i.bb.min[k]) - p[k]).max(p[k] - f64::from(i.bb.max[k])).max(0.0));
                    dot(out, out)
                };
                let stands = |i: &kiln_oracle::Inst| !i.unseen && !i.bb.is_empty() && !flat(i);
                let near = (0..geo.insts.len()).filter(|&k| stands(&geo.insts[k])).min_by(|&a, &b| gap(&geo.insts[a]).total_cmp(&gap(&geo.insts[b])));
                near.is_some_and(|k| t.insts.contains(&k))
            }
            LightKind::Sun => true,
            _ => {
                let a = unit(col(&self.m, 2)).map(|x| -x);
                let near = dot(to, a);
                near > 0.0 && far(to, a.map(|x| x * near)) < t.radius()
            }
        }
    }
}

/// The main lamp of `v`: the one that gives most on the camera's side, else the one that gives most.
pub fn main(v: &[Read]) -> Option<usize> {
    let best = |front: bool| {
        (0..v.len())
            .filter(|&i| v[i].got() > 0.0 && (!front || v[i].side.abs() <= 90.0))
            .max_by(|&a, &b| v[a].got().total_cmp(&v[b].got()))
    };
    best(true).or_else(|| best(false))
}

/// `+0.5 stops`: twice the light is one more.
pub(crate) fn stops(x: f64) -> String {
    let x = (x * 10.0).round() / 10.0;
    format!("{}{} stop{}", if x > 0.0 { "+" } else { "" }, num(x), if x.abs() == 1.0 { "" } else { "s" })
}

/// `at Bottle: +0.5 stops; side -145 up 25, looks 15° wide`: the lamp `i` of `v` for the reader.
pub fn line(geo: &Geo, t: &Target, v: &[Read], i: usize) -> String {
    let r = &v[i];
    let whole = |x: f64| kiln_oracle::report::num(x, 0);
    let name = |k: Option<usize>| k.map_or("something".into(), |k| geo.insts[k].name.clone());
    let what = if !r.shown {
        "nothing, it is hidden".into()
    } else if r.left_out {
        "nothing, its only= names other things".into()
    } else if r.level <= 0.0 {
        match r.light {
            _ if r.light.power <= 0.0 => "nothing, no power",
            _ if r.light.sky && r.up < 0.0 => "nothing, the sun is down",
            _ => "nothing, it shines past it",
        }
        .into()
    } else if r.stopped >= 1.0 {
        format!("nothing, {} hides it", name(r.by))
    } else {
        let part = if r.stopped > 0.0 { format!(", {}% stopped by {}", whole(100.0 * r.stopped), name(r.by)) } else { String::new() };
        match main(v) {
            Some(k) if k != i => stops((r.level / v[k].level).log2()) + &part,
            _ => format!("{} W/m2, main lamp{part}", num(digits(r.level, 2))),
        }
    };
    format!("at {}: {what}; side {} up {}, looks {}° wide", t.name, whole(r.side), whole(r.up), whole(r.wide.max(0.5)))
}

/// `!` for a lamp that points at the thing and does not reach it, or is over three stops below the main one: nobody sees it.
pub fn faint(s: &Scene, geo: &Geo, t: &Target, v: &[Read]) -> String {
    let Some(k) = main(v) else { return String::new() };
    let mut out = String::new();
    for r in v.iter().filter(|r| r.id != v[k].id && r.shown && r.light.power > 0.0) {
        if r.stopped >= 1.0 {
            if let (true, Some(b)) = (r.aimed(geo, t), r.by) {
                out += &format!("\n! light {} never reaches {}: {} hides it", r.name, t.name, geo.insts[b].name);
            }
            continue;
        }
        let x = (r.level / v[k].level).log2();
        if r.level <= 0.0 || x >= -3.0 || !r.aimed(geo, t) {
            continue;
        }
        let p = crate::look::power_kv(s, &r.name, r.light.power * 2f64.powf(-2.0 - x) as f32);
        out += &format!(
            "\n! light {} reaches {} at {} against {}: nobody sees it; {p} gives -2{}",
            r.name,
            t.name,
            stops(x),
            v[k].name,
            crate::review::fix(&format!("light {} {p}", r.name))
        );
    }
    out
}

/// Lies on the ground, or is the ground.
fn flat(i: &kiln_oracle::Inst) -> bool {
    let d = i.bb.size();
    d[2] <= 0.1 * d[0].max(d[1])
}

/// What the light is measured at when nobody says: the thing the camera shows, else all there is.
pub fn shown(s: &Scene, geo: &Geo, cam: Option<Id>, assets: &mut kiln_io::glb::Assets) -> Option<Target> {
    let of = |id: Id| Target::new(s, geo, &[id]);
    cam.and_then(|c| kiln_io::views::subjects(s, assets).ok()?.into_iter().find(|v| v.0 == c).and_then(|v| of(v.1))).or_else(|| {
        // no camera: what is no ground, else everything
        let top: Vec<Id> = geo.insts.iter().filter(|i| !i.unseen).map(|i| i.id).collect();
        let up: Vec<Id> = geo.insts.iter().filter(|i| !i.unseen && !flat(i)).map(|i| i.id).collect();
        let mut t = Target::new(s, geo, if up.is_empty() { &top } else { &up })?;
        t.name = "the middle".into();
        Some(t)
    })
}

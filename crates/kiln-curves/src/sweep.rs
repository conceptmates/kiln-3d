//! An outline along a path, a line turned round z, one outline into the next.
use crate::flat;
use crate::path::{self, add, cross, dot, len, mul, sub, unit, Kind, Path, D3};
use crate::shape::Shape;
use crate::{Args, Made, Part, World};

/// An outline across the path: x to its right, y up.
struct Outline {
    pts: Vec<[f64; 2]>,
    closed: bool,
    /// A ribbon or a box: it stays level instead of turning with the path.
    level: bool,
}

fn outline(s: &str, sides: usize) -> Result<Outline, String> {
    let bad = |want: &str| format!("shape {s}: {want}");
    let nums = |t: &str, n: usize, want: &str| -> Result<Vec<f64>, String> {
        let v: Option<Vec<f64>> = t.split(',').map(|x| x.parse().ok().filter(|x: &f64| x.is_finite() && *x > 0.0)).collect();
        v.filter(|v| v.len() == n).ok_or_else(|| bad(want))
    };
    let (pts, closed, level) = match s.split_once(':') {
        Some(("round", t)) => {
            let r = nums(t, 1, "round:RADIUS")?[0];
            let a = |i: usize| (i as f64 / sides as f64 * std::f64::consts::TAU).sin_cos();
            ((0..sides).map(|i| [a(i).1 * r, a(i).0 * r]).collect(), true, false)
        }
        Some(("ribbon", t)) => {
            let w = nums(t, 1, "ribbon:WIDTH")?[0] / 2.0;
            (vec![[w, 0.0], [-w, 0.0]], false, true)
        }
        Some(("box", t)) => {
            let v = nums(t, 2, "box:WIDTH,HEIGHT")?;
            let (w, h) = (v[0] / 2.0, v[1] / 2.0);
            (vec![[-w, -h], [w, -h], [w, h], [-w, h]], true, true)
        }
        Some((k, _)) => return Err(bad(&format!("no shape '{k}'; round:R, ribbon:W, box:W,H, \"x,y x,y ..\" or \"M..Z\""))),
        None => {
            let p = path::plane(s, Kind::Poly, false, 1).map_err(|e| format!("shape: {e}"))?;
            // points are the corners of a surface; path data says itself whether it closes
            let closed = p.closed || (p.pts.len() > 2 && !s.trim_start().starts_with(['M', 'm']));
            (p.pts.iter().map(|p| [p[0], p[1]]).collect(), closed, true)
        }
    };
    let mut pts: Vec<[f64; 2]> = pts;
    if closed && flat::area(&pts) < 0.0 {
        pts.reverse();
    }
    Ok(Outline { pts, closed, level })
}

/// A cross section of the path: right, up, and how a corner stretches it.
#[derive(Clone, Copy)]
struct Frame {
    side: D3,
    up: D3,
    /// Towards the inside of the corner, and how much wider it is there.
    bend: D3,
    wide: f64,
}

fn frames(p: &Path, level: bool, twist: f64) -> Vec<Frame> {
    let n = p.pts.len();
    let dir = |i: usize| unit(sub(p.pts[(i + 1) % n], p.pts[i % n]));
    let count = n + usize::from(p.closed);
    let mut out: Vec<Frame> = vec![];
    let mut dirs = vec![];
    for i in 0..count {
        let (a, b) = match (p.closed, i) {
            (true, _) => (dir((i + n - 1) % n), dir(i % n)),
            (false, 0) => (dir(0), dir(0)),
            (false, _) if i == n - 1 => (dir(n - 2), dir(n - 2)),
            _ => (dir(i - 1), dir(i)),
        };
        let mut t = unit(add(a, b));
        if len(t) == 0.0 {
            t = b; // straight back
        }
        // half the angle between the two pieces
        let half = dot(t, b).clamp(0.05, 1.0);
        dirs.push(t);
        out.push(Frame { side: [0.0; 3], up: [0.0; 3], bend: unit(sub(b, a)), wide: (1.0 / half).min(4.0) });
    }
    let z = [0.0, 0.0, 1.0];
    let across = |t: D3| {
        let s = unit(cross(t, z));
        if len(cross(t, z)) > 1e-3 {
            s
        } else {
            [1.0, 0.0, 0.0]
        }
    };
    if level && dirs.iter().all(|t| t[2].abs() < 0.985) {
        for (f, t) in out.iter_mut().zip(&dirs) {
            f.side = across(*t);
        }
    } else {
        // carried along without turning about the path
        out[0].side = across(dirs[0]);
        for i in 1..count {
            let v = sub(p.pts[i % n], p.pts[i - 1]);
            let reflect = |x: D3, v: D3| if dot(v, v) > 0.0 { sub(x, mul(v, 2.0 * dot(v, x) / dot(v, v))) } else { x };
            let (r, t) = (reflect(out[i - 1].side, v), reflect(dirs[i - 1], v));
            let r = reflect(r, sub(dirs[i], t));
            out[i].side = unit(sub(r, mul(dirs[i], dot(r, dirs[i]))));
        }
        if p.closed {
            // what is left at the seam is spread over the length
            let (a, b, t) = (out[0].side, out[count - 1].side, dirs[0]);
            let left = dot(cross(b, a), t).atan2(dot(a, b));
            let l = p.lengths();
            for i in 0..count {
                let (s, c) = (left * l[i] / l[count - 1]).sin_cos();
                let f = &mut out[i];
                f.side = add(mul(f.side, c), mul(cross(dirs[i], f.side), s));
            }
        }
    }
    let l = p.lengths();
    for i in 0..count {
        let f = &mut out[i];
        let up = cross(f.side, dirs[i]);
        let (s, c) = (twist.to_radians() * l[i] / l[count - 1]).sin_cos();
        (f.side, f.up) = (add(mul(f.side, c), mul(up, s)), sub(mul(up, c), mul(f.side, s)));
    }
    if p.closed && len(sub(out[0].side, out[count - 1].side)) < 1e-6 {
        out[count - 1] = out[0]; // the same place to the last bit, so the seam has no gap
    }
    out
}

impl Frame {
    fn place(&self, at: D3, [x, y]: [f64; 2]) -> D3 {
        let o = add(mul(self.side, x), mul(self.up, y));
        add(at, add(o, mul(self.bend, dot(o, self.bend) * (self.wide - 1.0))))
    }
}

/// Rings of points along a path, joined. `ring(i, t)`: the outline at ring `i`, `t` from 0 to 1.
fn join(p: &Path, f: &[Frame], closed: bool, caps: bool, ring: impl Fn(f64) -> Vec<[f64; 2]>) -> Result<Shape, String> {
    let mut m = Shape::default();
    let l = p.lengths();
    let all = l[l.len() - 1];
    let mut rows: Vec<Vec<(u32, [f32; 2])>> = vec![];
    for (i, f) in f.iter().enumerate() {
        let o = ring(l[i] / all);
        let at = p.pts[i % p.pts.len()];
        let ids: Vec<u32> = o.iter().map(|q| m.point(f.place(at, *q))).collect();
        let n = o.len();
        let mut u = 0.0;
        let mut row = vec![(ids[0], [0.0, l[i] as f32])];
        for k in 1..n + usize::from(closed) {
            let (a, b) = (o[k - 1], o[k % n]);
            u += (a[0] - b[0]).hypot(a[1] - b[1]);
            row.push((ids[k % n], [u as f32, l[i] as f32]));
        }
        rows.push(row);
    }
    for w in rows.windows(2) {
        for k in 1..w[0].len() {
            m.quad([w[0][k - 1], w[0][k], w[1][k], w[1][k - 1]]);
        }
    }
    if closed && caps && !p.closed {
        for (row, t, back) in [(&rows[0], 0.0, true), (&rows[rows.len() - 1], 1.0, false)] {
            let o = ring(t);
            if flat::area(&o).abs() < 1e-18 {
                continue; // a tip
            }
            for t in flat::fill_ring(&o)? {
                let c = t.map(|k| (row[k].0, o[k].map(|v| v as f32)));
                m.tri.push(if back { [c[0], c[2], c[1]] } else { c });
            }
        }
    }
    // right x up looks back along the path
    m.flip();
    Ok(m)
}

fn made(m: Shape) -> Made {
    Made { parts: vec![Part { prim: m.prim(), color: None }], notes: vec![] }
}

/// A list of values spread evenly over 0 to 1.
fn along(v: &[f64], t: f64) -> f64 {
    let x = t.clamp(0.0, 1.0) * (v.len() - 1) as f64;
    let i = (x as usize).min(v.len().saturating_sub(2));
    let b = v.get(i + 1).copied().unwrap_or(v[i]);
    v[i] + (b - v[i]) * (x - i as f64)
}

/// More points where something changes along a straight piece.
fn finer(p: Path, steps: usize) -> Path {
    let l = p.lengths();
    let step = l[l.len() - 1] / steps as f64;
    let n = p.pts.len();
    let mut pts = vec![];
    for i in 0..l.len() - 1 {
        let (a, b) = (p.pts[i], p.pts[(i + 1) % n]);
        let k = ((l[i + 1] - l[i]) / step).ceil().max(1.0) as usize;
        pts.extend((0..k).map(|j| add(a, mul(sub(b, a), j as f64 / k as f64))));
    }
    if !p.closed {
        pts.push(p.pts[n - 1]);
    }
    Path { pts, closed: p.closed }
}

pub(crate) fn curve(a: &Args, w: &World) -> Result<Made, String> {
    let kind = a.kind(Kind::Smooth)?;
    let res = a.res()?;
    let mut p = path::space(a.text("path").ok_or("path= is needed: points \"x,y,z x,y,z ..\" or objects \"A,B\"")?, kind, a.on("closed", false)?, res, w.object)?;
    let o = outline(a.text("shape").unwrap_or("round:0.05"), a.num("sides", 16.0, 3.0..=512.0)? as usize)?;
    let size = a.nums("size")?.unwrap_or(vec![1.0]);
    if size.iter().any(|s| *s < 0.0) {
        return Err("size: 0 or more".into());
    }
    let twist = a.num("twist", 0.0, -1e6..=1e6)?;
    if twist != 0.0 || size.len() > 1 {
        let turns = (twist.abs() / 10.0).ceil() as usize;
        p = finer(p, turns.max((size.len() - 1) * res).clamp(1, 20_000));
    }
    if p.pts.len() * o.pts.len() > 8_000_000 {
        return Err("too fine: lower res= or sides=".into());
    }
    let f = frames(&p, o.level, twist);
    let ring = |t: f64| {
        let s = along(&size, t);
        o.pts.iter().map(|q| [q[0] * s, q[1] * s]).collect()
    };
    Ok(made(join(&p, &f, o.closed, a.on("caps", true)?, ring)?))
}

pub(crate) fn lathe(a: &Args) -> Result<Made, String> {
    let s = a.text("path").ok_or("path= is needed: \"radius,height radius,height ..\"")?;
    let p = path::plane(s, a.kind(Kind::Poly)?, false, a.res()?)?;
    if let Some(q) = p.pts.iter().find(|q| q[0] < 0.0) {
        return Err(format!("radius {}: 0 or more", q[0]));
    }
    let sides = a.num("sides", 64.0, 3.0..=2048.0)? as usize;
    let angle = a.num("angle", 360.0, 0.1..=360.0)?;
    if p.pts.len() * sides > 8_000_000 {
        return Err("too fine: lower res= or sides=".into());
    }
    let mut m = Shape::default();
    let l = p.lengths();
    let n = p.pts.len();
    let wide = p.pts.iter().fold(0.0f64, |w, q| w.max(q[0]));
    let turn = angle.to_radians();
    let row = |i: usize, m: &mut Shape| -> Vec<(u32, [f32; 2])> {
        let q = p.pts[i % n];
        (0..=sides)
            .map(|k| {
                let t = k as f64 / sides as f64;
                // the seam meets exactly
                let (s, c) = if k == sides && angle == 360.0 { (0.0, 1.0) } else { (t * turn).sin_cos() };
                (m.point([q[0] * c, q[0] * s, q[2] + q[1]]), [(t * turn * wide) as f32, l[i] as f32])
            })
            .collect()
    };
    let rows: Vec<_> = (0..n + usize::from(p.closed)).map(|i| row(i, &mut m)).collect();
    for w in rows.windows(2) {
        for k in 0..sides {
            m.quad([w[0][k], w[0][k + 1], w[1][k + 1], w[1][k]]);
        }
    }
    // outwards also when the line goes down
    let v: f64 = (1..rows.len()).map(|i| (p.pts[i % n], p.pts[i - 1])).map(|(b, a)| (b[0] + a[0]) * (b[1] - a[1])).sum();
    if v < 0.0 {
        m.flip();
    }
    Ok(made(m))
}

/// `n` points round an outline, from the one straight to the right of its middle on, its corners among them.
fn even(o: &[[f64; 2]], n: usize) -> Vec<[f64; 2]> {
    let m = o.len();
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for p in o {
        for k in 0..2 {
            (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k]));
        }
    }
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    let mut l = vec![0.0];
    for i in 0..m {
        let (a, b) = (o[i], o[(i + 1) % m]);
        l.push(l[i] + (a[0] - b[0]).hypot(a[1] - b[1]));
    }
    let all = l[m];
    // where the outline crosses the line to the right
    let start = (0..m)
        .filter_map(|i| {
            let (a, b) = (o[i], o[(i + 1) % m]);
            let (ya, yb) = (a[1] - mid[1], b[1] - mid[1]);
            let t = if ya == 0.0 { 0.0 } else if ya * yb < 0.0 { ya / (ya - yb) } else { return None };
            Some((a[0] + (b[0] - a[0]) * t, l[i] + (l[i + 1] - l[i]) * t))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(0.0, |x| x.1);
    let mut s: Vec<f64> = (0..n).map(|k| k as f64 / n as f64 * all).collect();
    let mut taken = vec![false; n];
    for i in 0..m {
        let d = |a: [f64; 2], b: [f64; 2]| unit([b[0] - a[0], b[1] - a[1], 0.0]);
        if dot(d(o[(i + m - 1) % m], o[i]), d(o[i], o[(i + 1) % m])) < 0.866 {
            let at = (l[i] - start).rem_euclid(all);
            let k = (at / all * n as f64).round() as usize % n;
            if !std::mem::replace(&mut taken[k], true) {
                s[k] = at;
            }
        }
    }
    s.iter()
        .map(|s| {
            let s = (s + start).rem_euclid(all);
            let i = l.partition_point(|x| *x <= s).clamp(1, m) - 1;
            let (a, b) = (o[i], o[(i + 1) % m]);
            let t = if l[i + 1] > l[i] { (s - l[i]) / (l[i + 1] - l[i]) } else { 0.0 };
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        })
        .collect()
}

pub(crate) fn loft(a: &Args, w: &World) -> Result<Made, String> {
    let sides = a.num("sides", 64.0, 3.0..=1024.0)? as usize;
    let kind = a.kind(Kind::Smooth)?;
    let res = a.res()?;
    let mut rings: Vec<Vec<[f64; 2]>> = vec![];
    for s in a.text("shapes").ok_or("shapes= is needed: \"box:1,1 round:0.4\"")?.split_whitespace() {
        let o = outline(s, sides)?;
        if !o.closed {
            return Err(format!("shapes: {s} has no inside; round:R or box:W,H"));
        }
        rings.push(even(&o.pts, sides));
    }
    if rings.len() < 2 {
        return Err("shapes: two or more, with a space between them".into());
    }
    let at = match a.nums("at")? {
        None => (0..rings.len()).map(|i| i as f64 / (rings.len() - 1) as f64).collect(),
        Some(v) if v.len() == rings.len() && v.windows(2).all(|w| w[0] < w[1]) && v[0] >= 0.0 && v[v.len() - 1] <= 1.0 => v,
        Some(_) => return Err(format!("at: {} rising numbers from 0 to 1, one for each outline", rings.len())),
    };
    let p = path::space(a.text("path").unwrap_or("0,0,0 0,0,1"), kind, false, res, w.object)?;
    let twist = a.num("twist", 0.0, -1e6..=1e6)?;
    let steps = ((rings.len() - 1) * res).max((twist.abs() / 10.0).ceil() as usize).min(20_000);
    let mut p = finer(p, steps);
    // a ring exactly where each outline sits
    let l = p.lengths();
    let all = l[l.len() - 1];
    let mut s: Vec<f64> = l.iter().map(|x| x / all).chain(at.iter().copied()).collect();
    s.sort_by(f64::total_cmp);
    s.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    p = Path { pts: s.iter().map(|t| p.at(&l, t * all).0).collect(), closed: false };
    let f = frames(&p, true, twist);
    let ring = |t: f64| -> Vec<[f64; 2]> {
        let i = at.partition_point(|x| *x <= t + 1e-9).clamp(1, at.len() - 1) - 1;
        let x = ((t - at[i]) / (at[i + 1] - at[i])).clamp(0.0, 1.0);
        let g = |j: isize| &rings[j.clamp(0, rings.len() as isize - 1) as usize];
        let i = i as isize;
        let (a, b, c, d) = (g(i - 1), g(i), g(i + 1), g(i + 2));
        (0..sides)
            .map(|k| {
                std::array::from_fn(|e| {
                    if kind == Kind::Poly || rings.len() == 2 {
                        return b[k][e] + (c[k][e] - b[k][e]) * x;
                    }
                    let (m0, m1) = ((c[k][e] - a[k][e]) / 2.0, (d[k][e] - b[k][e]) / 2.0);
                    let (x2, x3) = (x * x, x * x * x);
                    (2.0 * x3 - 3.0 * x2 + 1.0) * b[k][e] + (x3 - 2.0 * x2 + x) * m0 + (3.0 * x2 - 2.0 * x3) * c[k][e] + (x3 - x2) * m1
                })
            })
            .collect()
    };
    Ok(made(join(&p, &f, true, a.on("caps", true)?, ring)?))
}

#[cfg(test)]
mod tests {
    use crate::testing::*;
    use std::f64::consts::PI;

    #[test]
    fn solids_are_closed_and_as_large_as_they_should_be() {
        let near = |a: f64, b: f64| assert!((a - b).abs() < b.abs() * 0.01, "{a} instead of {b}");
        // a straight pipe, a bent box with full width in its corner, a ring
        near(volume(&make("curve", &[("path", "0,0,0 0,0,2"), ("shape", "round:0.5"), ("sides", "64")]).unwrap()), PI * 0.5);
        near(volume(&make("curve", &[("path", "0,0,0 2,0,0 2,2,0"), ("as", "poly"), ("shape", "box:0.2,0.1")]).unwrap()), 4.0 * 0.02);
        let ring = "M1,0 A1,1 0 0 1 -1,0 A1,1 0 0 1 1,0 Z";
        near(volume(&make("curve", &[("path", ring), ("shape", "round:0.1"), ("sides", "64")]).unwrap()), 2.0 * PI * PI * 0.01);
        // between objects, thinning out to a tip
        near(volume(&make("curve", &[("path", "A,B"), ("shape", "round:0.3"), ("size", "1,0"), ("sides", "64")]).unwrap()), PI * 0.09 / 3.0);
        // a cylinder from the lathe, written downwards
        near(volume(&make("lathe", &[("path", "0,2 0.5,2 0.5,0 0,0")]).unwrap()), PI * 0.5);
        // box to round
        let v = volume(&make("loft", &[("shapes", "box:1,1 round:0.5"), ("path", "0,0,0 0,0,2")]).unwrap());
        assert!(v > PI * 0.5 && v < 2.0, "{v}");
        // corners that go inwards, with points along the straight sides
        let l = "M0,0 L2,0 L2,1 L1,1 L1,2 L0,2 Z".replace(' ', "");
        near(volume(&make("loft", &[("shapes", format!("{l} {l}").as_str())]).unwrap()), 3.0);
        near(volume(&make("loft", &[("shapes", "box:2,1 box:2,1 box:2,1"), ("twist", "90"), ("res", "40")]).unwrap()), 2.0);
    }

    #[test]
    fn a_road_stays_level_and_its_length_is_its_v() {
        let m = make("curve", &[("path", "0,0,0 4,0,1 8,4,2"), ("shape", "ribbon:2")]).unwrap();
        let p = &m.parts[0].prim;
        assert!(p.normals.iter().all(|n| n[2] > 0.9), "looks up");
        let v = p.uv0.iter().fold(0.0f32, |m, u| m.max(u[1]));
        assert!(v > 9.0 && v < 11.0, "{v}");
        assert_eq!(p.uv0.iter().fold(0.0f32, |m, u| m.max(u[0])), 2.0);
    }

    #[test]
    fn mistakes_say_what_to_write() {
        for (r, a, want) in [
            ("curve", vec![], "path= is needed"),
            ("curve", vec![("path", "0,0,0 1,0,0"), ("shape", "tube:3")], "round:R"),
            ("curve", vec![("path", "0,0,0 1,0,0"), ("shape", "round:-1")], "round:RADIUS"),
            ("curve", vec![("path", "0,0,0 1,0,0"), ("as", "wavy")], "smooth"),
            ("curve", vec![("path", "0,0,0 1,0,0"), ("res", "0")], "1 to 200"),
            ("lathe", vec![("path", "0,0 -1,1")], "radius -1"),
            ("loft", vec![("shapes", "round:1")], "two or more"),
            ("loft", vec![("shapes", "round:1 round:2"), ("at", "0,2")], "rising"),
        ] {
            let e = make(r, &a).unwrap_err();
            assert!(e.contains(want), "{r} {a:?}: {e}");
        }
    }
}

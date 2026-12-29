//! `paint` lines ([`kiln_ir::paint`]) as pictures: the painted parts of a mesh get their own copy of the material with
//! the paint already in its colour, gloss, glow and glass pictures, so every renderer sees an ordinary textured mesh.
//!
//! Points are placed in metres along the object's axes and go to the nearest place on the surface. Every texel knows
//! where it lies on the object, so a stroke runs over UV seams and edges without a break. A part whose UVs overlap
//! (all six sides of a cube share one square) or are missing gets a new layout; its other pictures move along.
use crate::glb::Assets;
use kiln_geo::Stat;
use kiln_ir::noise::rand;
use kiln_ir::paint::{Paint, PaintKind};
use kiln_ir::{AssetRef, Id, Material, MeshData, MeshSrc, ObjKind, PrimData, Scene, Tex, TexSlot, TexXf, Wrap};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

type V3 = [f32; 3];

/// Widest picture made.
const MAX: usize = 4096;
/// Texels between two pieces of a new layout, and how far colours run over the edge of a piece.
pub(crate) const GUTTER: usize = 4;
/// Standard deviation of the noise behind dirt.
const SPREAD: f32 = 0.168;
/// Texels across the radius of the finest detail.
const FINE: f32 = 6.0;

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul(a: V3, k: f32) -> V3 {
    a.map(|v| v * k)
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
fn unit(a: V3) -> V3 {
    let l = len(a);
    if l > 1e-20 {
        mul(a, 1.0 / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}
fn mix(a: V3, b: V3, t: f32) -> V3 {
    add(a, mul(sub(b, a), t))
}
/// 0 at `a`, 1 at `b` (which may be the smaller one), smooth between.
fn step(a: f32, b: f32, x: f32) -> f32 {
    let d = b - a;
    let t = ((x - a) / if d.abs() < 1e-9 { 1e-9 } else { d }).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// Two directions across `n`.
fn across(n: V3) -> (V3, V3) {
    let a = if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0] };
    let t = unit(cross(a, n));
    (t, cross(n, t))
}

/// Triangles in metres along the object's axes.
struct Tri {
    prim: usize,
    p: [V3; 3],
    /// Of the plane, times twice the area.
    n: V3,
}

/// Nearest point of triangle `t` to `q`, as weights of its corners.
fn nearest_in(q: V3, t: &[V3; 3]) -> V3 {
    // Ericson, Real-Time Collision Detection, 5.1.5
    let (ab, ac, ap) = (sub(t[1], t[0]), sub(t[2], t[0]), sub(q, t[0]));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let bp = sub(q, t[1]);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3).max(1e-30);
        return [1.0 - v, v, 0.0];
    }
    let cp = sub(q, t[2]);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6).max(1e-30);
        return [1.0 - w, 0.0, w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(1e-30);
        return [0.0, 1.0 - w, w];
    }
    let d = 1.0 / (va + vb + vc).max(1e-30);
    [1.0 - (vb + vc) * d, vb * d, vc * d]
}

pub(crate) fn blend(t: &[V3; 3], w: V3) -> V3 {
    add(add(mul(t[0], w[0]), mul(t[1], w[1])), mul(t[2], w[2]))
}

/// The surface: nearest point and the direction it faces.
fn snap(tris: &[Tri], q: V3) -> (V3, V3) {
    let best = |a: (f32, usize), b: (f32, usize)| if b.0 < a.0 || (b.0 == a.0 && b.1 < a.1) { b } else { a };
    let far = |i: usize| {
        let p = blend(&tris[i].p, nearest_in(q, &tris[i].p));
        let d = sub(p, q);
        (dot(d, d), i)
    };
    let none = (f32::MAX, usize::MAX);
    let (_, i) = if tris.len() > 4096 {
        (0..tris.len()).into_par_iter().with_min_len(2048).map(far).reduce(|| none, best)
    } else {
        (0..tris.len()).map(far).fold(none, best)
    };
    tris.get(i).map_or((q, [0.0, 0.0, 1.0]), |t| (blend(&t.p, nearest_in(q, &t.p)), unit(t.n)))
}

/// A bit of paint between two points of the surface.
struct Dab {
    a: V3,
    b: V3,
    ra: f32,
    rb: f32,
    na: V3,
    nb: V3,
    /// Way along the stroke, metres, and how far through it (0..1).
    u: [f32; 2],
    t: [f32; 2],
}

impl Dab {
    fn dot(p: V3, n: V3, r: f32) -> Dab {
        Dab { a: p, b: p, ra: r, rb: r, na: n, nb: n, u: [0.0; 2], t: [0.0; 2] }
    }
    /// Ball around everything it can reach.
    fn ball(&self) -> (V3, f32) {
        (mix(self.a, self.b, 0.5), len(sub(self.b, self.a)) * 0.5 + self.ra.max(self.rb) * 1.6)
    }
}

/// A `paint` line ready to be looked up.
struct Coat<'a> {
    p: &'a Paint,
    dabs: Vec<Dab>,
    /// Dirt: size of its spots, reach of a corner, height of the lowest point along `down`.
    size: f32,
    reach: f32,
    floor: f32,
    /// A stamp's picture, and which way is down.
    img: Option<Arc<Img>>,
    down: V3,
}

fn dabs(p: &Paint, tris: &[Tri], down: V3) -> Vec<Dab> {
    let mut out = vec![];
    match p.kind {
        PaintKind::Dirt => {}
        // the radius comes with the picture: `object`
        PaintKind::Stamp => {
            for q in &p.at {
                let (c, n) = snap(tris, *q);
                out.push(Dab::dot(c, n, p.size));
            }
        }
        PaintKind::Stroke => {
            let on: Vec<V3> = p.at.iter().map(|q| snap(tris, *q).0).collect();
            let all: f32 = on.windows(2).map(|w| len(sub(w[1], w[0]))).sum();
            if on.len() == 1 || all < p.r * 0.05 {
                let (q, n) = snap(tris, on[0]);
                return vec![Dab::dot(q, n, p.r)];
            }
            let pace = (p.r * 0.5).max(all / 600.0);
            let (mut u, mut last) = (0.0, snap(tris, on[0]));
            for w in on.windows(2) {
                let k = (len(sub(w[1], w[0])) / pace).ceil().max(1.0) as usize;
                for i in 1..=k {
                    let next = snap(tris, mix(w[0], w[1], i as f32 / k as f32));
                    let l = len(sub(next.0, last.0));
                    out.push(Dab {
                        a: last.0,
                        b: next.0,
                        ra: p.r,
                        rb: p.r,
                        na: last.1,
                        nb: next.1,
                        u: [u, u + l],
                        t: [u / all, (u + l) / all],
                    });
                    u += l;
                    last = next;
                }
            }
        }
        PaintKind::Splat => {
            for (k, q) in p.at.iter().enumerate() {
                let ran = |i: u32, c: u32| rand(p.seed.wrapping_add(k as u32 * 7919), i, c);
                let (c, n) = snap(tris, *q);
                out.push(Dab::dot(c, n, p.r));
                let (t, b) = across(n);
                for i in 0..p.drops {
                    let (s, co) = (ran(i, 0) * std::f32::consts::TAU).sin_cos();
                    let dir = add(mul(t, co), mul(b, s));
                    let way = p.r * (1.08 + 1.9 * ran(i, 1).powi(2));
                    // small ones are many, and the far ones are small
                    let r = p.r * (0.025 + 0.13 * ran(i, 2).powi(3)) * (2.4 * p.r / (way + 1.4 * p.r));
                    let from = add(c, mul(dir, way));
                    let (a, na) = snap(tris, from);
                    if len(sub(a, from)) > p.r * 0.6 {
                        continue; // past the edge of the object
                    }
                    let (e, nb) = snap(tris, add(from, mul(dir, r * 3.0 * ran(i, 3))));
                    out.push(Dab { a, b: e, ra: r, rb: r * 0.55, na, nb, u: [0.0; 2], t: [0.0; 2] });
                }
                // fingers where it burst outwards
                let fingers = if p.ragged > 0.0 { p.drops * 3 / 4 } else { 0 };
                for i in 0..fingers {
                    let (s, co) = ((i as f32 + ran(i, 20)) / fingers as f32 * std::f32::consts::TAU).sin_cos();
                    let dir = add(mul(t, co), mul(b, s));
                    let long = p.r * (1.0 + p.ragged * (0.15 + 1.1 * ran(i, 21).powi(3)));
                    let (a, na) = snap(tris, add(c, mul(dir, p.r * 0.6)));
                    let to = add(c, mul(dir, long));
                    let (e, nb) = snap(tris, to);
                    if len(sub(e, to)) < p.r * 0.5 {
                        let w = p.r * (0.05 + 0.05 * ran(i, 22));
                        out.push(Dab { a, b: e, ra: w * 2.2, rb: w * 0.6, na, nb, u: [0.0; 2], t: [0.0; 2] });
                        out.push(Dab::dot(e, nb, w * 0.9));
                    }
                }
                if p.drip > 0.0 {
                    let side = unit(cross(n, down));
                    for i in 0..5u32 {
                        let x = (i as f32 + 0.2 + 0.6 * ran(i, 10)) / 5.0 * 1.6 - 0.8;
                        let r = p.r * (0.045 + 0.05 * ran(i, 11));
                        let long = p.r * 0.5 + p.drip * (0.25 + 0.75 * ran(i, 12));
                        let mut at = snap(tris, add(c, mul(side, x * p.r)));
                        let (mut gone, pace) = (0.0, (r * 1.5).max(long / 60.0));
                        while gone < long {
                            let run = sub(down, mul(at.1, dot(down, at.1)));
                            if len(run) < 0.3 {
                                break; // flat: it stays where it is
                            }
                            let next = snap(tris, add(at.0, mul(unit(run), pace)));
                            let l = len(sub(next.0, at.0));
                            if l < pace * 0.3 {
                                break;
                            }
                            gone += l;
                            out.push(Dab { a: at.0, b: next.0, ra: r, rb: r, na: at.1, nb: next.1, u: [0.0; 2], t: [0.0; 2] });
                            at = next;
                        }
                        out.push(Dab::dot(at.0, at.1, r * 1.45));
                    }
                }
            }
        }
    }
    out
}

/// Surface around a point, in cells: how much of it stands over the plane there says how deep a corner is.
struct Near {
    cell: f32,
    r: f32,
    map: HashMap<[i32; 3], (V3, f32)>,
}

impl Near {
    fn new(tris: &[Tri], r: f32) -> Near {
        let all: f32 = tris.iter().map(|t| len(t.n) * 0.5).sum();
        let (cell, n) = (r * 0.5, 60_000.0);
        let mut map: HashMap<[i32; 3], (V3, f32)> = HashMap::new();
        for (i, t) in tris.iter().enumerate() {
            let area = len(t.n) * 0.5;
            let k = (area / all.max(1e-20) * n).ceil().max(1.0) as u32;
            for j in 0..k {
                let (a, b) = (rand(1, i as u32, 2 * j).sqrt(), rand(1, i as u32, 2 * j + 1));
                let p = blend(&t.p, [1.0 - a, a * (1.0 - b), a * b]);
                let e = map.entry(p.map(|v| (v / cell).floor() as i32)).or_insert(([0.0; 3], 0.0));
                let w = area / k as f32;
                *e = (add(e.0, mul(p, w)), e.1 + w);
            }
        }
        for e in map.values_mut() {
            e.0 = mul(e.0, 1.0 / e.1.max(1e-30));
        }
        Near { cell, r, map }
    }

    /// 0 on a flat or round part, 1 in the corner of two walls.
    fn corner(&self, p: V3, n: V3) -> f32 {
        let c = p.map(|v| (v / self.cell).floor() as i32);
        let mut sum = 0.0;
        for x in -2..=2 {
            for y in -2..=2 {
                for z in -2..=2 {
                    let Some((q, area)) = self.map.get(&[c[0] + x, c[1] + y, c[2] + z]) else { continue };
                    let d = sub(*q, p);
                    let l = len(d);
                    if l < self.r && l > 1e-9 {
                        sum += area * (dot(n, d) / l - 0.12).max(0.0) * (1.0 - l / self.r);
                    }
                }
            }
        }
        (3.6 * sum / (self.r * self.r)).min(1.0)
    }
}

impl Coat<'_> {
    /// How much of the paint is at `p`, which faces `n`; `px` is the size of a texel there.
    fn at(&self, dabs: &[&Dab], near: Option<&Near>, p: V3, n: V3, px: f32, down: V3) -> f32 {
        let o = self.p;
        let shift = (o.seed % 1000) as f32 * 7.31;
        let noise = |p: V3, k: f32| fbm(mul(add(p, mul([1.0, 0.7, 0.4], shift * self.size)), k / self.size), 4);
        if o.kind == PaintKind::Dirt {
            // in spreads of the noise: the noise passes this mark on `amount` of the surface
            let mut want = match o.amount.clamp(0.0, 1.0) {
                a if a < 1e-3 => -4.0,
                a if a > 0.999 => 4.0,
                a => (a / (1.0 - a)).ln() / 1.7,
            };
            if let Some(g) = near.filter(|_| o.gaps > 0.0) {
                want += 5.0 * o.gaps * g.corner(p, n);
            }
            if o.low > 0.0 {
                want += 4.0 * (1.0 - (self.floor - dot(p, down)) / o.low).clamp(0.0, 1.0);
            }
            if !o.at.is_empty() {
                let d = o.at.iter().map(|q| len(sub(*q, p))).fold(f32::MAX, f32::min) / o.r;
                want -= 8.0 * step(0.5, 1.0, d);
            }
            let w = 0.15 + 1.6 * o.soft;
            if want < -3.0 - w {
                return 0.0;
            }
            let spots = (noise(p, 1.0) + 0.16 * noise(p, 7.0)) / SPREAD;
            return step(-w, w, spots + want);
        }
        let (mut best, mut skin) = (0.0f32, f32::MAX);
        for d in dabs {
            let ab = sub(d.b, d.a);
            let l2 = dot(ab, ab);
            let t = if l2 > 0.0 { (dot(sub(p, d.a), ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let (c, r) = (mix(d.a, d.b, t), d.ra + (d.rb - d.ra) * t);
            let v = sub(p, c);
            let far = len(v);
            if far > r * 1.6 + px {
                continue;
            }
            // the brush comes from the outside: not through a thin plate, hardly around a sharp edge
            let on = unit(mix(d.na, d.nb, t));
            let faces = step(-0.05, 0.4, dot(n, on));
            let fade = (o.soft * r).max(px);
            if o.kind == PaintKind::Stroke {
                let (dir, u) = (unit(ab), d.u[0] + (d.u[1] - d.u[0]) * t);
                let side = dot(v, cross(on, dir)) / o.r;
                let hair = fbm([side * 9.0 + shift, u / o.r * 0.22, 3.7], 3);
                let edge = r * (1.0 - o.ragged * (0.10 + 0.30 * hair.max(-0.3)));
                let through = d.t[0] + (d.t[1] - d.t[0]) * t;
                // the brush runs dry towards its end
                let dry = o.ragged * (0.35 + 0.9 * through * through);
                let gone = step(0.16, -0.10, fbm([side * 13.0 + shift, u / o.r * 0.16, 9.1], 3) + 0.62 - dry);
                best = best.max(step(edge + fade * 0.5, edge - fade * 0.5, far) * (1.0 - gone) * faces);
            } else {
                // blobs are lobed, small drops nearly round; where two meet their outlines flow together
                let k = o.ragged * (r / o.r).clamp(0.2, 1.0);
                let lobes = fbm(add(mul(unit(add(v, mul(on, 1e-6))), 1.3), [shift, r * 91.0, c[0] * 3.1]), 2);
                let d = far - r * (1.0 + 0.7 * k * lobes) + (1.0 - faces) * r;
                let near = 0.07 * o.r;
                let h = (near - (skin - d).abs()).max(0.0) / near;
                skin = skin.min(d) - 0.25 * h * h * near;
                best = best.max(step(fade * 0.5, -fade * 0.5, skin));
            }
        }
        best
    }

    /// A stamp at `p`, which faces `n`: its colour, and how much of it is there. The picture stands upright, on a floor it reads
    /// upright from above with +y up; it does not go round edges.
    fn stamp(&self, dabs: &[&Dab], p: V3, n: V3, px: f32) -> (V3, f32) {
        let Some(img) = &self.img else { return ([0.0; 3], 0.0) };
        let (wide, high) = (self.p.size, self.p.size * img.h as f32 / img.w as f32);
        let mut best = ([0.0; 3], 0.0);
        for d in dabs {
            let faces = step(0.2, 0.6, dot(n, d.na));
            let v = sub(p, d.a);
            // a wall with real relief, but not the next wall behind it
            if faces <= 0.0 || dot(v, d.na).abs() > 0.25 * wide.min(high) {
                continue;
            }
            let flat = |a: V3| sub(a, mul(d.na, dot(a, d.na)));
            let mut up = flat(mul(self.down, -1.0));
            if len(up) < 0.2 {
                up = flat([0.0, 1.0, 0.0]);
            }
            let up = unit(up);
            let (x, y) = (dot(v, cross(up, d.na)), dot(v, up));
            let (s, c) = self.p.turn.to_radians().sin_cos();
            let (x, y) = (x * c + y * s, y * c - x * s);
            let edge = (wide * 0.5 - x.abs()).min(high * 0.5 - y.abs());
            let fade = (self.p.soft * 0.5 * wide.min(high)).max(px);
            let there = step(-0.5 * px, fade - 0.5 * px, edge);
            if there <= 0.0 {
                continue;
            }
            let look = Look { img: img.clone(), xf: None, wrap: Wrap::Clamp, uv: 0 };
            let t = look.at([x / wide + 0.5, 0.5 - y / high]);
            let a = t[3] * there * faces;
            if a > best.1 {
                best = (std::array::from_fn(|k| linear(t[k]) * self.p.color[k]), a);
            }
        }
        best
    }

    /// Its colour at `p`: dirt is a little lighter and darker from grain to grain.
    fn color(&self, p: V3) -> V3 {
        match self.p.kind {
            PaintKind::Dirt => mul(self.p.color, (1.0 + 1.1 * fbm(mul(p, 23.0 / self.size), 3)).max(0.3)),
            _ => self.p.color,
        }
    }

    /// The finest thing it draws, metres.
    fn detail(&self) -> f32 {
        match self.p.kind {
            PaintKind::Dirt => self.size * 0.35,
            PaintKind::Stroke => self.p.r * 0.5,
            PaintKind::Splat => self.p.r * 0.3,
            // as sharp as the picture, up to 400 texels over its width
            PaintKind::Stamp => FINE * self.p.size / self.img.as_ref().map_or(1.0, |i| i.w as f32).clamp(1.0, 400.0),
        }
    }
}

// ---------------------------------------------------------------- layout

/// Does the part's UV set give every place its own texels? The share of the square it fills, if so.
pub(crate) fn own_layout(d: &PrimData, areas: &[f32]) -> Option<f32> {
    const N: usize = 512;
    if d.uv0.len() != d.positions.len() || d.uv0.is_empty() {
        return None;
    }
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for i in &d.indices {
        let u = d.uv0[*i as usize];
        for k in 0..2 {
            lo[k] = lo[k].min(u[k]);
            hi[k] = hi[k].max(u[k]);
        }
    }
    if (0..2).any(|k| !lo[k].is_finite() || !hi[k].is_finite() || hi[k] - (lo[k] + 1e-3).floor() > 1.001) {
        return None;
    }
    let mut hits = vec![0u8; N * N];
    let (mut flat, mut all, mut fill) = (0.0, 0.0, 0.0);
    for (t, area) in d.indices.as_chunks::<3>().0.iter().zip(areas) {
        let u = t.map(|i| d.uv0[i as usize]);
        let a = 0.5 * ((u[1][0] - u[0][0]) * (u[2][1] - u[0][1]) - (u[2][0] - u[0][0]) * (u[1][1] - u[0][1])).abs();
        all += area;
        fill += a;
        if a < 1e-10 {
            flat += area;
        }
        cover(&u, N, |x, y| {
            let h = &mut hits[(y % N) * N + x % N];
            *h = h.saturating_add(1);
        });
    }
    let on = hits.iter().filter(|h| **h > 0).count();
    let twice = hits.iter().filter(|h| **h > 1).count();
    (flat <= all * 0.01 && twice * 100 <= on).then_some(fill.clamp(1e-6, 1.0))
}

/// Every pixel of an `n` wide square whose middle is in the triangle.
pub(crate) fn cover(u: &[[f32; 2]; 3], n: usize, mut f: impl FnMut(usize, usize)) {
    let p = u.map(|c| [c[0] * n as f32 - 0.5, c[1] * n as f32 - 0.5]);
    let e = |a: [f32; 2], b: [f32; 2], x: f32, y: f32| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
    let area = e(p[0], p[1], p[2][0], p[2][1]);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let lo = |k: usize| p.iter().map(|c| c[k]).fold(f32::MAX, f32::min).ceil().max(0.0) as usize;
    let hi = |k: usize| p.iter().map(|c| c[k]).fold(f32::MIN, f32::max).floor().min((n * 2) as f32);
    let (x1, y1) = (hi(0), hi(1));
    if x1 < 0.0 || y1 < 0.0 {
        return;
    }
    let s = area.signum();
    for y in lo(1)..=y1 as usize {
        for x in lo(0)..=x1 as usize {
            let (a, b) = (x as f32, y as f32);
            if (0..3).all(|k| e(p[k], p[(k + 1) % 3], a, b) * s >= 0.0) {
                f(x, y);
            }
        }
    }
}

/// Weights of the place of a triangle that is nearest to `at`.
pub(crate) fn nearest(u: &[[f32; 2]; 3], at: [f32; 2]) -> [f32; 3] {
    let w = weights(u, at);
    if w.iter().all(|w| *w >= 0.0) {
        return w;
    }
    let on = |k: usize| {
        let (a, b) = (u[k], u[(k + 1) % 3]);
        let (d, q) = ([b[0] - a[0], b[1] - a[1]], [at[0] - a[0], at[1] - a[1]]);
        let s = ((d[0] * q[0] + d[1] * q[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-30)).clamp(0.0, 1.0);
        let mut w = [0.0; 3];
        (w[k], w[(k + 1) % 3]) = (1.0 - s, s);
        ((q[0] - d[0] * s).powi(2) + (q[1] - d[1] * s).powi(2), w)
    };
    [on(0), on(1), on(2)].into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(w, |x| x.1)
}

/// Every pixel of an `n` wide picture that the triangle touches: what is thinner than a pixel has some too.
pub(crate) fn touch(u: &[[f32; 2]; 3], n: usize, mut f: impl FnMut(usize, usize)) {
    let p = u.map(|c| c.map(|x| x * n as f32));
    let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let to = |x: f32| x.clamp(0.0, n as f32 - 1.0) as usize;
    let lo = |k: usize| to(p.iter().map(|c| c[k]).fold(f32::MAX, f32::min));
    let hi = |k: usize| to(p.iter().map(|c| c[k]).fold(f32::MIN, f32::max));
    for (y, x) in (lo(1)..=hi(1)).flat_map(|y| (lo(0)..=hi(0)).map(move |x| (y, x))) {
        let on = (0..3).all(|k| {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            let d = [b[0] - a[0], b[1] - a[1]];
            // of its middle, and how much nearer the nearest corner is
            let mid = d[0] * (y as f32 + 0.5 - a[1]) - d[1] * (x as f32 + 0.5 - a[0]);
            mid * area.signum() + 0.5 * (d[0].abs() + d[1].abs()) >= 0.0
        });
        if on {
            f(x, y);
        }
    }
}

// ---------------------------------------------------------------- pictures

/// An RGBA picture, first row on top.
pub(crate) struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 4]>,
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Img, String> {
    let (w, h, px) = if crate::webp::is_webp(bytes) {
        crate::webp::decode(bytes)?
    } else {
        let i = image::load_from_memory(bytes).map_err(|e| e.to_string())?.to_rgba8();
        (i.width(), i.height(), i.into_raw())
    };
    Ok(Img { w: w as usize, h: h as usize, px: px.as_chunks::<4>().0.to_vec() })
}

/// One texture of a material, read as the renderers read it.
struct Look {
    img: Arc<Img>,
    xf: Option<TexXf>,
    wrap: Wrap,
    uv: u32,
}

impl Look {
    /// The stored values (not linear), 0..1.
    fn at(&self, uv: [f32; 2]) -> [f32; 4] {
        let [u, v] = self.xf.map_or(uv, |x| x.at(uv));
        let (w, h) = (self.img.w as i64, self.img.h as i64);
        let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
        let (i, j) = (x.floor(), y.floor());
        let on = |i: i64, n: i64| match self.wrap {
            Wrap::Repeat => i.rem_euclid(n),
            Wrap::Clamp => i.clamp(0, n - 1),
            Wrap::Mirror => {
                let k = i.rem_euclid(2 * n);
                k.min(2 * n - 1 - k)
            }
        };
        let get = |i: i64, j: i64| self.img.px[(on(j, h) * w + on(i, w)) as usize].map(|v| f32::from(v) / 255.0);
        let (i0, j0) = (i as i64, j as i64);
        let (a, b, c, d) = (get(i0, j0), get(i0 + 1, j0), get(i0, j0 + 1), get(i0 + 1, j0 + 1));
        let (x, y) = (x - i, y - j);
        std::array::from_fn(|k| (a[k] * (1.0 - x) + b[k] * x) * (1.0 - y) + (c[k] * (1.0 - x) + d[k] * x) * y)
    }

    /// Texels across a whole UV square.
    fn wide(&self) -> f32 {
        let s = self.xf.map_or(1.0, |x| x.scale[0].abs().max(x.scale[1].abs()));
        self.img.w.max(self.img.h) as f32 * s
    }
}

pub(crate) fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// What a picture of the painted part holds.
#[derive(Clone, Copy, PartialEq)]
enum Makes {
    /// Colour with the paint on it; alpha stays.
    Colour,
    /// Roughness (G) and metal (B).
    Gloss,
    /// What was there, gone under the paint. `true` = a colour.
    Gone(bool),
    /// What was there, moved to the new layout.
    Moved,
    /// A normal map, turned to the new layout.
    Turned,
    /// Only the paint, how much covers in alpha: for a graph to lay over its own colour.
    Layer,
    /// Roughness (G) and metal (B) of only the paint, and how much its roughness counts (R).
    LayerGloss,
}

struct Pic {
    slot: TexSlot,
    makes: Makes,
    from: Option<Look>,
}

fn file_word(s: &str) -> String {
    s.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).collect()
}

/// A painted part: its material now, and the density of its new layout if it got one.
#[derive(Clone)]
struct Part {
    mat: Material,
    wish: Option<f32>,
}

/// Parts and note, as written beside the pictures.
type Saved = (Vec<Option<(Material, Option<f32>)>>, Option<String>);

/// What one object became.
struct Made {
    parts: Vec<Option<Part>>,
    mesh: Option<MeshData>,
    note: Option<String>,
}

/// Lay the coats over one part. `d` has the layout to paint in, `old` the one its pictures use now.
#[allow(clippy::too_many_arguments)]
fn draw(coats: &[Coat], near: Option<&Near>, d: &PrimData, old: &PrimData, tris: &[&Tri], scale: V3, mat: &Material, pics: &[Pic], n: usize, down: V3) -> Option<Vec<Vec<[u8; 4]>>> {
    let index = d.indices.as_chunks::<3>().0;
    let was = old.indices.as_chunks::<3>().0;
    let off = tile(d);
    let uvs = |t: &[u32; 3]| t.map(|i| [d.uv0[i as usize][0] - off[0], d.uv0[i as usize][1] - off[1]]);
    let mut map = vec![u32::MAX; n * n];
    for (i, t) in index.iter().enumerate() {
        cover(&uvs(t), n, |x, y| map[(y % n) * n + x % n] = i as u32);
    }
    const T: usize = 32;
    let bands: Vec<(Vec<Vec<[u8; 4]>>, bool)> = (0..n.div_ceil(T))
        .into_par_iter()
        .map(|band| {
            let rows = band * T..((band + 1) * T).min(n);
            let mut out: Vec<Vec<[u8; 4]>> = pics.iter().map(|_| vec![[0; 4]; rows.len() * n]).collect();
            let mut any = false;
            let mut here: Vec<(usize, usize, usize, V3, V3, V3)> = Vec::with_capacity(T * T);
            for tx in 0..n.div_ceil(T) {
                here.clear();
                for y in rows.clone() {
                    for x in tx * T..((tx + 1) * T).min(n) {
                        let i = map[y * n + x];
                        if i == u32::MAX {
                            continue;
                        }
                        let u = uvs(&index[i as usize]);
                        // the picture repeats: the triangle may lie one square further
                        let q = [(x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32];
                        let w = weights(&u, q);
                        let tri = tris[i as usize];
                        let p = blend(&tri.p, w);
                        let nn = if d.normals.len() == d.positions.len() {
                            let c = index[i as usize].map(|k| d.normals[k as usize]);
                            let v = blend(&c, w);
                            unit(std::array::from_fn(|k| v[k] / scale[k].max(1e-9)))
                        } else {
                            unit(tri.n)
                        };
                        here.push((y, x, i as usize, w, p, nn));
                    }
                }
                if here.is_empty() {
                    continue;
                }
                let mid = mul(here.iter().fold([0.0; 3], |a, h| add(a, h.4)), 1.0 / here.len() as f32);
                let wide = here.iter().map(|h| len(sub(h.4, mid))).fold(0.0, f32::max);
                let close: Vec<Vec<&Dab>> = coats
                    .iter()
                    .map(|c| {
                        let hit = |d: &&Dab| {
                            let (m, r) = d.ball();
                            len(sub(m, mid)) < r + wide
                        };
                        c.dabs.iter().filter(hit).collect()
                    })
                    .collect();
                for &(y, x, i, w, p, nn) in &here {
                    let tri = tris[i];
                    let u = uvs(&index[i]);
                    let flat = ((u[1][0] - u[0][0]) * (u[2][1] - u[0][1]) - (u[2][0] - u[0][0]) * (u[1][1] - u[0][1])).abs();
                    let px = (len(tri.n) / flat.max(1e-20)).sqrt() / n as f32;
                    // the paint alone: colour and gloss of what lies on top, and how much covers
                    let (mut col, mut rough, mut metal, mut all) = ([0.0f32; 3], 0.0f32, 0.0f32, 0.0f32);
                    for (c, dabs) in coats.iter().zip(&close) {
                        if c.p.kind != PaintKind::Dirt && dabs.is_empty() {
                            continue;
                        }
                        let (own, a) = match c.p.kind {
                            PaintKind::Stamp => c.stamp(dabs, p, nn, px),
                            _ => (c.color(p), c.at(dabs, near, p, nn, px, down)),
                        };
                        let a = a * c.p.alpha;
                        if a <= 0.0 {
                            continue;
                        }
                        let sum = a + all * (1.0 - a);
                        let k = a / sum;
                        col = mix(col, own, k);
                        rough += (c.p.rough - rough) * k;
                        metal += (c.p.metal - metal) * k;
                        all = sum;
                    }
                    any |= all > 0.004;
                    // half covered, the metal keeps its own shine and the dirt its dullness: one number for both would
                    // give a pale rim, so the gloss follows whichever of the two is the metal
                    let lead = (mat.metal - metal).clamp(-1.0, 1.0);
                    let late = if lead > 0.0 { step(0.55, 1.0, all) } else { step(0.0, 0.45, all) };
                    let dull = all + (late - all) * lead.abs();
                    let uv_was = |set: u32| {
                        let s = if set == 0 { &old.uv0 } else { &old.uv1 };
                        let c = was[i].map(|k| s.get(k as usize).copied().unwrap_or_default());
                        [0, 1].map(|k| c[0][k] * w[0] + c[1][k] * w[1] + c[2][k] * w[2])
                    };
                    let over = |a: f32, b: f32| a + (b - a) * all;
                    for (pic, out) in pics.iter().zip(&mut out) {
                        let raw = pic.from.as_ref().map_or([1.0; 4], |l| l.at(uv_was(l.uv)));
                        out[(y - rows.start) * n + x] = match pic.makes {
                            Makes::Colour => {
                                let vc = match mat.vertex_color && old.colors.len() == old.positions.len() {
                                    true => {
                                        let c = was[i].map(|k| old.colors[k as usize]);
                                        std::array::from_fn(|k| c[0][k] * w[0] + c[1][k] * w[1] + c[2][k] * w[2])
                                    }
                                    false => [1.0f32; 4],
                                };
                                let c: V3 = std::array::from_fn(|k| over(linear(raw[k]) * mat.base[k] * vc[k], col[k]));
                                let c = c.map(crate::tex2d::srgb8);
                                [c[0], c[1], c[2], byte(raw[3] * mat.base[3] * vc[3])]
                            }
                            Makes::Gloss => [255, byte(raw[1] * mat.rough + (rough - raw[1] * mat.rough) * dull), byte(over(raw[2] * mat.metal, metal)), 255],
                            Makes::Gone(true) => {
                                let c = [0, 1, 2].map(|k| crate::tex2d::srgb8(linear(raw[k]) * (1.0 - all)));
                                [c[0], c[1], c[2], 255]
                            }
                            Makes::Gone(false) => {
                                let c = [0, 1, 2].map(|k| byte(raw[k] * (1.0 - all)));
                                [c[0], c[1], c[2], byte(raw[3])]
                            }
                            Makes::Moved => raw.map(byte),
                            Makes::Turned => {
                                let a = frame(&tri.p, &was[i].map(|k| old.uv0[k as usize]), nn);
                                let b = frame(&tri.p, &index[i].map(|k| d.uv0[k as usize]), nn);
                                let m = [0, 1, 2].map(|k| raw[k] * 2.0 - 1.0);
                                let v = add(add(mul(a.0, m[0]), mul(a.1, m[1])), mul(nn, m[2]));
                                let v = unit([dot(v, b.0), dot(v, b.1), dot(v, nn)]);
                                [byte(v[0] * 0.5 + 0.5), byte(v[1] * 0.5 + 0.5), byte(v[2] * 0.5 + 0.5), 255]
                            }
                            Makes::Layer => {
                                let c = col.map(crate::tex2d::srgb8);
                                [c[0], c[1], c[2], byte(all)]
                            }
                            Makes::LayerGloss => [byte(dull), byte(rough), byte(metal), 255],
                        };
                    }
                }
            }
            (out, any)
        })
        .collect();
    if !bands.iter().any(|b| b.1) {
        return None;
    }
    let mut out: Vec<Vec<[u8; 4]>> = pics.iter().map(|_| Vec::with_capacity(n * n)).collect();
    for (b, _) in bands {
        for (o, b) in out.iter_mut().zip(b) {
            o.extend(b);
        }
    }
    // colours run a little over the edges of the pieces, the rest gets the mean, so far-off views blend in no stray colour
    let mut edge: Vec<u32> = (0..(n * n) as u32).filter(|i| map[*i as usize] != u32::MAX).collect();
    let step = |i: u32, k: usize| {
        let (x, y) = (i as usize % n, i as usize / n);
        match k {
            0 => y * n + (x + 1) % n,
            1 => y * n + (x + n - 1) % n,
            2 => (y + 1) % n * n + x,
            _ => (y + n - 1) % n * n + x,
        }
    };
    let mean: Vec<[u8; 4]> = out
        .iter()
        .map(|o| {
            let mut s = [0u64; 4];
            for i in &edge {
                (0..4).for_each(|k| s[k] += u64::from(o[*i as usize][k]));
            }
            s.map(|v| (v / edge.len().max(1) as u64) as u8)
        })
        .collect();
    for _ in 0..2 * GUTTER {
        let mut next = vec![];
        for i in edge {
            for k in 0..4 {
                let j = step(i, k);
                if map[j] == u32::MAX {
                    map[j] = 0;
                    out.iter_mut().for_each(|o| o[j] = o[i as usize]);
                    next.push(j as u32);
                }
            }
        }
        edge = next;
    }
    for (o, m) in out.iter_mut().zip(mean) {
        for (p, _) in o.iter_mut().zip(&map).filter(|x| *x.1 == u32::MAX) {
            *p = m;
        }
    }
    Some(out)
}

/// The unit square the UVs of a part lie in.
fn tile(d: &PrimData) -> [f32; 2] {
    let lo = |k: usize| d.indices.iter().map(|i| d.uv0[*i as usize][k]).fold(f32::MAX, f32::min);
    [0, 1].map(|k| (lo(k) + 1e-3).floor())
}

pub(crate) fn weights(u: &[[f32; 2]; 3], q: [f32; 2]) -> V3 {
    let e = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0]);
    let (a, b, c) = (e(u[1], u[2]), e(u[2], u[0]), e(u[0], u[1]));
    let s = a + b + c;
    if s.abs() < 1e-20 {
        return [1.0 / 3.0; 3];
    }
    [a / s, b / s, c / s]
}

/// Directions on the object that a normal map's red and green mean (green is up in the picture, against v).
pub(crate) fn frame(p: &[V3; 3], u: &[[f32; 2]; 3], n: V3) -> (V3, V3) {
    let (e1, e2) = (sub(p[1], p[0]), sub(p[2], p[0]));
    let (d1, d2) = ([u[1][0] - u[0][0], u[1][1] - u[0][1]], [u[2][0] - u[0][0], u[2][1] - u[0][1]]);
    let det = d1[0] * d2[1] - d2[0] * d1[1];
    let s = if det < 0.0 { -1.0 } else { 1.0 };
    let x = mul(sub(mul(e1, d2[1]), mul(e2, d1[1])), s);
    let up = mul(sub(mul(e1, d2[0]), mul(e2, d1[0])), s);
    let x = unit(sub(x, mul(n, dot(n, x))));
    let y = cross(n, x);
    (x, if dot(y, up) < 0.0 { mul(y, -1.0) } else { y })
}

fn png_bytes(n: usize, px: &[[u8; 4]]) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, n as u32, n as u32);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Fast);
    let mut w = e.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(px.as_flattened()).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

// ---------------------------------------------------------------- the scene

/// Fowler-Noll-Vo.
struct Key(u64);

impl Key {
    fn add(&mut self, b: &[u8]) {
        for v in b {
            self.0 = (self.0 ^ u64::from(*v)).wrapping_mul(0x100_0000_01b3);
        }
    }
    fn file(&mut self, p: &Path) {
        let m = std::fs::metadata(p).ok();
        let t = m.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        self.add(format!("{} {:?} {:?}", p.display(), m.map(|m| m.len()), t.map(|t| t.as_nanos())).as_bytes());
    }
}

/// Paint every object that has `paint` lines. Copies made of one share its pictures.
pub(crate) fn lower(s: &mut Scene, assets: &mut Assets) -> Vec<Stat> {
    if s.objects.iter().all(|o| o.paint.is_empty()) {
        return vec![];
    }
    let world = kiln_geo::lower::worlds(s);
    let mut stats = vec![];
    // mesh, materials and paint of what was done, and what it became
    type Done = (Id, Vec<Id>, Vec<Paint>, Id, Vec<Id>);
    let mut done: Vec<Done> = vec![];
    let mut of: HashMap<String, Id> = HashMap::new();
    for i in 0..s.objects.len() {
        let coats = std::mem::take(&mut s.objects[i].paint);
        let ObjKind::Mesh(mi) = &s.objects[i].kind else { continue };
        if coats.is_empty() {
            continue;
        }
        let (mid, mats) = (mi.mesh, s.obj_mats(&s.objects[i]));
        if !done.iter().any(|d| d.0 == mid && d.1 == mats && d.2 == coats) {
            let t0 = Instant::now();
            // copies are painted as the object they were made of, which comes first
            let first = *of.entry(coats[0].name.clone()).or_insert(s.objects[i].id);
            let w = world.get(&first).copied();
            let made = object(s, i, mid, &mats, &coats, w, assets);
            let name = s.objects[i].name.clone();
            let mut st = Stat { obj: name.clone(), ..Default::default() };
            match made {
                Err(e) => st.err = Some(format!("paint: {e}")),
                Ok(m) => {
                    st.err = m.note.as_ref().map(|n| format!("paint: {n}"));
                    let mut id = || {
                        s.next_id += 1;
                        Id(s.next_id - 1)
                    };
                    let to = match &m.mesh {
                        Some(d) => {
                            let mut me = s.meshes.iter().find(|x| x.id == mid).cloned().expect("mesh");
                            me.id = id();
                            me.name = format!("{}~{name}", me.name);
                            me.src = MeshSrc::Inline(Box::new(d.clone()));
                            let to = me.id;
                            s.meshes.push(me);
                            to
                        }
                        None => mid,
                    };
                    // parts past the end of the list share its last material: written out, or they would get this one's paint
                    let mut now = mats.clone();
                    let bare = m.parts.iter().any(Option::is_none) && now.is_empty();
                    if bare {
                        let plain = Material::new(id(), &format!("Plain~{name}"));
                        now.push(plain.id);
                        s.materials.push(plain);
                    }
                    while now.len() < m.parts.len() && !now.is_empty() {
                        now.push(now[now.len() - 1]);
                    }
                    for (k, p) in m.parts.iter().enumerate() {
                        let Some(p) = p else { continue };
                        let mut mat = p.mat.clone();
                        mat.id = id();
                        mat.name = match k {
                            0 => format!("{}~{name}", mat.name),
                            _ => format!("{}~{name}.{k}", mat.name),
                        };
                        match now.get_mut(k) {
                            Some(x) => *x = mat.id,
                            None => now.push(mat.id),
                        }
                        s.materials.push(mat);
                    }
                    done.push((mid, mats.clone(), coats.clone(), to, now));
                }
            }
            st.ms = t0.elapsed().as_secs_f64() * 1000.0;
            if st.err.is_some() {
                stats.push(st);
            }
        }
        if let Some(d) = done.iter().find(|d| d.0 == mid && d.1 == mats && d.2 == coats) {
            let (to, now) = (d.3, d.4.clone());
            if let ObjKind::Mesh(mi) = &mut s.objects[i].kind {
                mi.mesh = to;
            }
            s.objects[i].mats = now;
        }
    }
    stats
}

type M4 = kiln_geo::geom::M4;

static KEPT: Mutex<Vec<(u64, Arc<Made>)>> = Mutex::new(vec![]);

#[allow(clippy::too_many_arguments)]
fn object(s: &Scene, at: usize, mid: Id, mats: &[Id], coats: &[Paint], world: Option<M4>, assets: &mut Assets) -> Result<Arc<Made>, String> {
    let name = &s.objects[at].name;
    let mesh = s.mesh(mid).ok_or("its mesh is missing")?;
    // metres along the object's axes; which of them points down
    let (mut scale, mut down) = ([1.0; 3], [0.0, 0.0, -1.0]);
    if let Some(m) = world {
        for k in 0..3 {
            let c = [m[k][0], m[k][1], m[k][2]];
            scale[k] = len(c).max(1e-9);
            down[k] = -c[2] / scale[k];
        }
        down = unit(down);
    }
    let falls = coats.iter().any(|p| (p.kind == PaintKind::Dirt && p.low > 0.0) || (p.kind == PaintKind::Splat && p.drip > 0.0) || p.kind == PaintKind::Stamp);
    let used: Vec<Material> = mats.iter().filter_map(|m| s.material(*m).cloned()).collect();
    let mut key = Key(0xcbf2_9ce4_8422_2325);
    key.add(format!("v3 {coats:?} {scale:?} {:?} {used:?}", falls.then_some(down.map(|v| (v * 1e4).round()))).as_bytes());
    match &mesh.src {
        MeshSrc::Ref(r) => {
            key.file(&assets.path(&r.file));
            key.add(r.to_string().as_bytes());
        }
        MeshSrc::Prim(p) => key.add(format!("{p:?}").as_bytes()),
        MeshSrc::Inline(d) => {
            for p in &d.prims {
                for v in p.positions.as_flattened().iter().chain(p.uv0.as_flattened()).chain(p.colors.as_flattened()) {
                    key.add(&v.to_bits().to_le_bytes());
                }
                p.indices.iter().for_each(|i| key.add(&i.to_le_bytes()));
            }
        }
    }
    for t in used.iter().flat_map(|m| m.tex.iter().map(|t| &t.src)).chain(coats.iter().filter_map(|c| c.tex.as_ref())) {
        key.file(&assets.path(&t.file));
    }
    let key = key.0;
    let home = assets.base.clone();
    let there = |m: &Made| {
        let mut t = m.parts.iter().flatten().flat_map(|p| &p.mat.tex);
        t.all(|t| !t.src.file.starts_with("tex/paint/") || home.join(&t.src.file).exists())
    };
    if let Some((_, m)) = KEPT.lock().unwrap().iter().find(|k| k.0 == key).filter(|k| there(&k.1)) {
        return Ok(m.clone());
    }
    let keep = |m: Made| {
        let m = Arc::new(m);
        let mut k = KEPT.lock().unwrap();
        k.retain(|x| x.0 != key);
        k.push((key, m.clone()));
        if k.len() > 24 {
            k.remove(0);
        }
        m
    };
    let data = kiln_geo::Source::mesh(&mut crate::geo::Src::new(assets), mesh).ok_or("its mesh cannot be read")?;
    if data.prims.iter().any(|p| p.mode != 4) {
        return Err("only triangles can be painted".into());
    }
    let mut data = data;
    for p in &mut data.prims {
        if p.indices.is_empty() {
            p.indices = (0..p.positions.len() as u32).collect();
        }
    }
    let mut tris = vec![];
    for (k, d) in data.prims.iter().enumerate() {
        for t in d.indices.as_chunks::<3>().0 {
            let p = t.map(|v| std::array::from_fn(|a| d.positions[v as usize][a] * scale[a]));
            tris.push(Tri { prim: k, p, n: cross(sub(p[1], p[0]), sub(p[2], p[0])) });
        }
    }
    if tris.is_empty() {
        return Err("its mesh is empty".into());
    }
    let dir = "tex/paint";
    let word = file_word(name);
    let side = assets.base.join(format!("{dir}/.{word}-{key:016x}.json"));
    let lay = |k: usize, wish: f32| kiln_geo::uv::dense(&data.prims[k], scale, wish, GUTTER, MAX);
    let moved = |parts: &[Option<Part>]| {
        parts.iter().flatten().any(|p| p.wish.is_some()).then(|| {
            let mut d = data.clone();
            for (k, p) in parts.iter().enumerate() {
                if let Some(w) = p.as_ref().and_then(|p| p.wish) {
                    d.prims[k] = lay(k, w).0;
                }
            }
            d
        })
    };
    // done before, by an earlier run
    if let Some((saved, note)) = std::fs::read(&side).ok().and_then(|b| serde_json::from_slice::<Saved>(&b).ok()) {
        let parts: Vec<Option<Part>> = saved.into_iter().map(|p| p.map(|(mat, wish)| Part { mat, wish })).collect();
        let m = Made { mesh: moved(&parts), parts, note };
        if there(&m) {
            return Ok(keep(m));
        }
    }

    // the coats, laid on the surface
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in tris.iter().flat_map(|t| &t.p) {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let wide = len(sub(hi, lo));
    let floor = tris.iter().flat_map(|t| &t.p).map(|p| dot(*p, down)).fold(f32::MIN, f32::max);
    let mut laid = vec![];
    for p in coats {
        let mut c = Coat { p, dabs: dabs(p, &tris, down), size: if p.size > 0.0 { p.size } else { wide * 0.1 }, reach: wide * 0.06, floor, img: None, down };
        if let Some(t) = &p.tex {
            let img = decode(&crate::mask::bytes(assets, t)?).map_err(|e| format!("{t}: {e}"))?;
            let half = p.size * 0.5 * (img.h as f32 / img.w as f32).hypot(1.0);
            c.dabs.iter_mut().for_each(|d| (d.ra, d.rb) = (half, half));
            c.img = Some(Arc::new(img));
        }
        laid.push(c);
    }
    let coats = laid;
    let far = coats.iter().flat_map(|c| c.p.at.iter()).map(|q| len(sub(snap(&tris, *q).0, *q))).fold(0.0, f32::max);
    let mut note = (far > wide * 0.5).then(|| format!("a point of at= is {far:.2} m away from the surface; at= is in metres from the object's origin"));
    let near = coats.iter().find(|c| c.p.kind == PaintKind::Dirt && c.p.gaps > 0.0).map(|c| Near::new(&tris, c.reach));
    let fine = coats.iter().map(Coat::detail).fold(f32::MAX, f32::min).max(wide * 1e-4);
    let mut parts: Vec<Option<Part>> = vec![];
    for (k, d) in data.prims.iter().enumerate() {
        let own: Vec<&Tri> = tris.iter().filter(|t| t.prim == k).collect();
        let touched = coats.iter().any(|c| {
            c.p.kind == PaintKind::Dirt
                || c.dabs.iter().any(|d| {
                    let (m, r) = d.ball();
                    own.iter().any(|t| len(sub(blend(&t.p, nearest_in(m, &t.p)), m)) <= r)
                })
        });
        if !touched || own.is_empty() {
            parts.push(None);
            continue;
        }
        let mat = mats.get(k).or(mats.last()).and_then(|m| s.material(*m)).cloned();
        let mat = mat.unwrap_or_else(|| Material::new(Id(0), "Paint"));
        let mut looks: HashMap<TexSlot, Look> = HashMap::new();
        for t in &mat.tex {
            let img = decode(&crate::mask::bytes(assets, &t.src)?).map_err(|e| format!("{}: {e}", t.src))?;
            looks.insert(t.slot, Look { img: Arc::new(img), xf: t.xf, wrap: t.wrap, uv: t.uv });
        }
        // enough texels for the finest detail, and for the pictures that are there now
        let areas: Vec<f32> = own.iter().map(|t| len(t.n) * 0.5).collect();
        let area: f32 = areas.iter().sum();
        let mut wish = FINE / fine;
        let fill = own_layout(d, &areas);
        let need = |fill: f32, wish: f32| (area / fill).sqrt() * wish;
        let sharp = looks.values().filter(|l| l.uv == 0).map(Look::wide).fold(0.0, f32::max);
        let own_size = fill.map(|f| (need(f, wish).max(sharp) * 0.75) as usize);
        let fits = own_size.is_some_and(|n| n <= MAX) || (fill.is_some() && need(fill.unwrap_or(1.0), wish) < 2.0 * MAX as f32);
        let (new, n, new_wish) = match own_size.filter(|_| fits) {
            Some(n) => (None, n.next_power_of_two().clamp(256, MAX), None),
            None => {
                // how dense the old pictures lie on the surface
                let uv: f32 = d.indices.as_chunks::<3>().0.iter().map(|t| {
                    let u = t.map(|i| d.uv0.get(i as usize).copied().unwrap_or_default());
                    0.5 * ((u[1][0] - u[0][0]) * (u[2][1] - u[0][1]) - (u[2][0] - u[0][0]) * (u[1][1] - u[0][1])).abs()
                }).sum();
                let dense = sharp * (uv / area.max(1e-20)).sqrt();
                wish = wish.max(dense);
                let (p, n, got) = lay(k, wish);
                if got < dense * 0.5 {
                    note = Some(format!("the pictures of {} are {:.0} times less sharp on it: they repeat, and paint needs a picture of the whole object", mat.name, dense / got));
                } else if got * fine < 2.0 {
                    note = Some(format!("the finest detail is {:.0} mm on this object, r= is too small for it", 2000.0 / got));
                }
                (Some(p), n, Some(wish))
            }
        };
        let pics = pics(&mat, &mut looks, &coats, new.is_some());
        let to = new.as_ref().unwrap_or(d);
        let Some(px) = draw(&coats, near.as_ref(), to, d, &own, scale, &mat, &pics, n, down) else {
            parts.push(None);
            continue;
        };
        let mut out = mat.clone();
        std::fs::create_dir_all(assets.base.join(dir)).map_err(|e| format!("{dir}: {e}"))?;
        let mut files = HashMap::new();
        for (p, px) in pics.iter().zip(&px) {
            let end = match p.makes {
                Makes::Layer => "layer".into(),
                Makes::LayerGloss => "layergloss".into(),
                _ => format!("{:?}", p.slot).to_lowercase(),
            };
            let f = format!("{dir}/{word}-{key:016x}-{k}{end}.png");
            write(&assets.base.join(&f), &png_bytes(n, px)?)?;
            if matches!(p.makes, Makes::Layer | Makes::LayerGloss) {
                files.insert(p.makes == Makes::LayerGloss, f);
                continue;
            }
            out.tex.retain(|t| t.slot != p.slot);
            out.tex.push(Tex { slot: p.slot, src: AssetRef::parse(&f), uv: 0, xf: None, wrap: Wrap::Repeat, filter: Default::default() });
            match p.makes {
                Makes::Colour => (out.base, out.vertex_color) = ([1.0; 4], false),
                Makes::Gloss => (out.rough, out.metal) = (1.0, 1.0),
                _ => {}
            }
        }
        out.tex.sort_by_key(|t| t.slot);
        if let Some(f) = files.get(&false) {
            over_graph(&mut out, f, files.get(&true).map(String::as_str))?;
        }
        parts.push(Some(Part { mat: out, wish: new_wish }));
    }
    if parts.iter().all(Option::is_none) {
        note = Some("nothing of it reaches the surface: at= is in metres from the object's origin".into());
    }
    if parts.iter().any(Option::is_some) {
        let saved: Saved = (parts.iter().map(|p| p.as_ref().map(|p| (p.mat.clone(), p.wish))).collect(), note.clone());
        write(&side, &serde_json::to_vec(&saved).map_err(|e| e.to_string())?)?;
        tidy(&assets.base.join(dir), &word);
    }
    Ok(keep(Made { mesh: moved(&parts), parts, note }))
}

/// Which pictures a painted part needs.
fn pics(mat: &Material, looks: &mut HashMap<TexSlot, Look>, coats: &[Coat], moved: bool) -> Vec<Pic> {
    let mut out = vec![];
    if mat.graph.is_some() {
        out.push(Pic { slot: TexSlot::Base, makes: Makes::Layer, from: None });
        out.push(Pic { slot: TexSlot::Mr, makes: Makes::LayerGloss, from: None });
    } else {
        out.push(Pic { slot: TexSlot::Base, makes: Makes::Colour, from: looks.remove(&TexSlot::Base) });
        let gloss = looks.remove(&TexSlot::Mr);
        if gloss.is_some() || coats.iter().any(|c| (c.p.rough - mat.rough).abs() > 0.02 || (c.p.metal - mat.metal).abs() > 0.02) {
            out.push(Pic { slot: TexSlot::Mr, makes: Makes::Gloss, from: gloss });
        }
        let shines = mat.emit_strength > 0.0 && mat.emit.iter().any(|v| *v > 0.0);
        for (slot, on, colour) in [
            (TexSlot::Emit, shines, true),
            (TexSlot::Transmission, mat.transmission > 0.0, false),
            (TexSlot::Clearcoat, mat.clearcoat > 0.0, false),
        ] {
            if on {
                out.push(Pic { slot, makes: Makes::Gone(colour), from: looks.remove(&slot) });
            }
        }
    }
    if moved {
        let mut left: Vec<TexSlot> = looks.iter().filter(|(_, l)| l.uv == 0).map(|(s, _)| *s).collect();
        left.sort();
        for slot in left {
            let makes = if matches!(slot, TexSlot::Normal | TexSlot::ClearcoatNormal) { Makes::Turned } else { Makes::Moved };
            out.push(Pic { slot, makes, from: looks.remove(&slot) });
        }
    }
    out
}

/// The paint over a material graph: every channel it sets, or the material has, ends under the layer.
fn over_graph(m: &mut Material, layer: &str, gloss: Option<&str>) -> Result<(), String> {
    use kiln_ir::MatArg;
    let mut g = m.graph.take().ok_or("no graph")?;
    let shines = m.emit_strength > 0.0 && m.emit.iter().any(|v| *v > 0.0);
    let base = [m.base[0], m.base[1], m.base[2]];
    let list: [(&str, MatArg, bool, &str, &str); 6] = [
        ("base", MatArg::V(base), true, "p", "p.alpha"),
        ("rough", MatArg::F(m.rough), true, "g.y", "g.x"),
        ("metal", MatArg::F(m.metal), true, "g.z", "p.alpha"),
        ("transmission", MatArg::F(m.transmission), m.transmission > 0.0, "0", "p.alpha"),
        ("emit", MatArg::V(m.emit), shines, "vec(0)", "p.alpha"),
        ("clearcoat", MatArg::F(m.clearcoat), m.clearcoat > 0.0, "0", "p.alpha"),
    ];
    let mut src = format!("p = image({layer:?}); g = image({:?}, space=data); ", gloss.unwrap_or(layer));
    let mut set = vec![];
    for (ch, own, has, to, by) in list {
        let was = g.out(ch).cloned();
        if was.is_none() && !has {
            continue;
        }
        let first = if matches!(own, MatArg::V(_)) { "vec(0.5)" } else { "0.5" };
        src += &format!("{ch} = mix({first}, {to}, {by}); ");
        set.push((ch, was.unwrap_or(own)));
    }
    let add = kiln_mat::graph(&src, &[]).map_err(|e| format!("graph: {}", e.first().map_or("?", |e| e.msg.as_str())))?;
    let n = g.nodes.len() as u32;
    let shift = |a: &mut MatArg| {
        if let MatArg::N { node, .. } = a {
            *node += n;
        }
    };
    let mut nodes = add.nodes;
    nodes.iter_mut().flat_map(|x| &mut x.args).for_each(|a| shift(&mut a.1));
    g.nodes.extend(nodes);
    for (ch, was) in set {
        let Some(mut to) = add.outs.iter().find(|o| o.0 == ch).map(|o| o.1.clone()) else { continue };
        shift(&mut to);
        let MatArg::N { node, .. } = to else { return Err(format!("{ch}: no node")) };
        let a = g.nodes[node as usize].args.iter_mut().find(|a| a.0 == "a").ok_or("mix without a")?;
        a.1 = was;
        g.outs.retain(|o| o.0 != ch);
        g.outs.push((ch.into(), to));
    }
    g.src = format!("{}; {src}", g.src.trim_end_matches([';', ' ']));
    m.graph = Some(g);
    Ok(())
}

/// Written beside and renamed, so nobody reads half a file.
fn write(p: &Path, b: &[u8]) -> Result<(), String> {
    let t = p.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&t, b).and_then(|()| std::fs::rename(&t, p)).map_err(|e| format!("{}: {e}", p.display()))
}

/// Pictures of older versions of an object go, but for the last three: another view may still show them.
fn tidy(dir: &Path, word: &str) {
    let Ok(list) = std::fs::read_dir(dir) else { return };
    let mut old: HashMap<String, (std::time::SystemTime, Vec<std::path::PathBuf>)> = HashMap::new();
    for e in list.flatten() {
        let f = e.file_name().to_string_lossy().into_owned();
        let rest = f.trim_start_matches('.').strip_prefix(word).and_then(|r| r.strip_prefix('-'));
        let Some(key) = rest.and_then(|r| r.get(..16)).filter(|k| k.bytes().all(|b| b.is_ascii_hexdigit())) else { continue };
        let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        let x = old.entry(key.into()).or_insert((t, vec![]));
        x.0 = x.0.max(t);
        x.1.push(e.path());
    }
    let mut old: Vec<_> = old.into_values().collect();
    old.sort_by_key(|x| std::cmp::Reverse(x.0));
    for p in old.iter().skip(4).flat_map(|x| &x.1) {
        let _ = std::fs::remove_file(p);
    }
}

fn fbm(p: V3, octaves: u32) -> f32 {
    let mut o = [0.0; 1];
    kiln_ir::noise::fbm_n(&p.map(|v| [v]), octaves, &mut o);
    o[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spread_of_the_dirt_noise() {
        let v: Vec<f32> = (0..20_000u32)
            .map(|i| {
                let p: V3 = std::array::from_fn(|k| rand(3, i, k as u32) * 60.0);
                fbm(p, 4) + 0.16 * fbm(mul(p, 7.0), 4)
            })
            .collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        let dev = (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt();
        assert!(mean.abs() < 0.02 && (dev / SPREAD - 1.0).abs() < 0.05, "mean {mean} spread {dev}");
    }

    #[test]
    fn a_normal_map_points_the_same_way_in_a_new_layout() {
        let p = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let t = Tri { prim: 0, p, n: [0.0, 0.0, 1.0] };
        let n = [0.0, 0.0, 1.0];
        // u to the right, v down the picture: red is +x, green (up) is +y
        let (x, y) = frame(&t.p, &[[0.0, 1.0], [1.0, 1.0], [0.0, 0.0]], n);
        assert!(dot(x, [1.0, 0.0, 0.0]) > 0.999 && dot(y, [0.0, 1.0, 0.0]) > 0.999, "{x:?} {y:?}");
        // turned by a quarter: u goes up, v to the right
        let (x, y) = frame(&t.p, &[[0.0, 0.0], [0.0, 1.0], [1.0, 0.0]], n);
        assert!(dot(x, [0.0, 1.0, 0.0]) > 0.999 && dot(y, [-1.0, 0.0, 0.0]) > 0.999, "{x:?} {y:?}");
        // mirrored
        let (x, y) = frame(&t.p, &[[1.0, 1.0], [0.0, 1.0], [1.0, 0.0]], n);
        assert!(dot(x, [-1.0, 0.0, 0.0]) > 0.999 && dot(y, [0.0, 1.0, 0.0]) > 0.999, "{x:?} {y:?}");
    }

    #[test]
    fn a_new_layout_gives_every_place_its_own_texels() {
        for prim in [kiln_ir::Prim::default_of("cube"), kiln_ir::Prim::default_of("torus"), kiln_ir::Prim::default_of("cylinder")].into_iter().flatten() {
            let d = crate::prim::build(&prim).prims[0].clone();
            let tris: Vec<Tri> = d
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| {
                    let p = t.map(|i| d.positions[i as usize]);
                    Tri { prim: 0, p, n: cross(sub(p[1], p[0]), sub(p[2], p[0])) }
                })
                .collect();
            let areas: Vec<f32> = tris.iter().map(|t| len(t.n) * 0.5).collect();
            let (new, n, k) = kiln_geo::uv::dense(&d, [1.0; 3], 200.0, GUTTER, MAX);
            assert!(own_layout(&new, &areas).is_some(), "{prim:?}: places share texels");
            assert!((k - 200.0).abs() < 1.0 && n <= MAX, "{prim:?}: {n} {k}");
            // the same corners at the same places, in the same order
            assert_eq!(new.indices.len(), d.indices.len());
            assert!(new.indices.iter().zip(&d.indices).all(|(a, b)| new.positions[*a as usize] == d.positions[*b as usize]));
            assert!(new.uv0.as_flattened().iter().all(|v| (0.0..=1.0).contains(v)));
        }
    }
}

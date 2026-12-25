//! The bump height of a compiled graph on the CPU, for real relief (`disp=bump`).
//!
//! The same register machine as `kiln_mat.metal` in vendor/jolteon, which the renderers run; the two give the same
//! numbers up to rounding. The noise, Voronoi, wave, magic, gradient, checker, brick, white noise, colour mixing,
//! HSV, map range and fresnel code is a port of Blender Cycles (`intern/cycles/kernel/svm/*.h`, `util/hash.h`):
//!   SPDX-FileCopyrightText: 2011-2022 Blender Foundation
//!   SPDX-License-Identifier: Apache-2.0 (text: LICENSES/Apache-2.0.txt)
//!   Changed for Kiln: rewritten in Rust for this register machine, with limits on loops and guards against bad numbers.
//! Perlin noise there is adapted from Open Shading Language:
//!   Copyright (c) 2009-2010 Sony Pictures Imageworks Inc., et al. All Rights Reserved.
//!   SPDX-License-Identifier: BSD-3-Clause (text: LICENSES/BSD-3-Clause-Cycles.txt)
// a number that is none becomes the lower limit, as on the GPU; `clamp` would keep it
#![allow(clippy::manual_clamp)]
use crate::{ops, Program};
use std::array::from_fn;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::ops::{Add, Mul, Neg, Sub};

/// What a graph may ask about a point of a surface nobody looks at yet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct At {
    /// In the world.
    pub pos: [f32; 3],
    /// In the object's own space.
    pub obj: [f32; 3],
    /// 0 to 1 over the object's bounds.
    pub gen: [f32; 3],
    /// Smooth normal in the world, and in the object's own space.
    pub normal: [f32; 3],
    pub own_normal: [f32; 3],
    /// V up.
    pub uv: [f32; 2],
    /// Place of the object.
    pub place: [f32; 3],
    /// The object's random number.
    pub rnd: f32,
    /// The material's own emission, for graphs that read it.
    pub emit: [f32; 3],
    /// Its other values, for graphs that read them: the numbers on its line, without its pictures.
    pub base: [f32; 3],
    pub metal: f32,
    pub rough: f32,
    pub alpha: f32,
}

impl At {
    /// Nowhere yet, with the numbers on the line of `m`.
    pub fn of(m: &kiln_ir::Material) -> At {
        let [r, g, b, alpha] = m.base;
        At { emit: m.emit, base: [r, g, b], metal: m.metal, rough: m.rough, alpha, ..At::default() }
    }
}

/// Colour of image `i` of the program at a place (V up); `true` = the nearest pixel, else smooth.
pub type Look<'a> = dyn Fn(usize, [f32; 2], bool) -> [f32; 4] + Sync + 'a;

impl Program {
    /// Whether the graph sets `bump`.
    pub fn has_bump(&self) -> bool {
        self.words.get(4).is_some_and(|n| *n > 0)
    }

    /// Whether that bump depends on the time.
    pub fn bump_moves(&self) -> bool {
        let bump = self.words.get(3).copied().unwrap_or(0);
        self.has_bump() && self.time.iter().any(|t| t.0 >= bump)
    }

    /// The `bump` height at a point, in metres.
    ///
    /// ```
    /// let g = kiln_mat::graph("bump = gradient(obj)*0.5", &[]).unwrap();
    /// let p = kiln_mat::compile(&g, &kiln_ir::Material::new(kiln_ir::Id(0), "")).unwrap();
    /// let at = kiln_mat::At { obj: [0.25, 0.0, 0.0], ..Default::default() };
    /// assert_eq!(p.bump(&at, &|_, _, _| [1.0; 4]), 0.125);
    /// ```
    pub fn bump(&self, at: &At, look: &Look) -> f32 {
        let w = |i: usize| self.words.get(i).copied().unwrap_or(0);
        run(self, w(3) as usize, w(4), at, look)[BUMP].x()
    }
}

impl Program {
    /// The light the graph gives off at a point at `seconds`, `frame`: colour times strength.
    ///
    /// ```
    /// let m = kiln_ir::Material::new(kiln_ir::Id(0), "");
    /// let g = kiln_mat::graph("emit = vec(1,0.5,0)*obj.x; emit_strength = 2", &[]).unwrap();
    /// let at = kiln_mat::At { obj: [0.5, 0.0, 0.0], ..Default::default() };
    /// assert_eq!(kiln_mat::compile(&g, &m).unwrap().emission(&at, 0.0, 0.0, &|_, _, _| [1.0; 4]), [1.0, 0.5, 0.0]);
    /// ```
    pub fn emission(&mut self, at: &At, seconds: f32, frame: f32, look: &Look) -> [f32; 3] {
        let e = self.outputs(at, seconds, frame, look)[EMIT].0;
        [e[0], e[1], e[2]]
    }

    /// How much of a point the graph makes glass at `seconds`, `frame`: its `transmission`.
    ///
    /// ```
    /// let m = kiln_ir::Material::new(kiln_ir::Id(0), "");
    /// let g = kiln_mat::graph("transmission = obj.x*(1 - metal)", &[]).unwrap();
    /// let at = kiln_mat::At { obj: [0.5, 0.0, 0.0], metal: 0.5, ..Default::default() };
    /// assert_eq!(kiln_mat::compile(&g, &m).unwrap().transmission(&at, 0.0, 0.0, &|_, _, _| [1.0; 4]), 0.25);
    /// ```
    pub fn transmission(&mut self, at: &At, seconds: f32, frame: f32, look: &Look) -> f32 {
        self.outputs(at, seconds, frame, look)[TRANSMISSION].x()
    }

    fn outputs(&mut self, at: &At, seconds: f32, frame: f32, look: &Look) -> [V; 17] {
        for &(w, s) in &self.time {
            self.words[w as usize] = if s { seconds } else { frame }.to_bits();
        }
        let w = |i: usize| self.words.get(i).copied().unwrap_or(0);
        run(self, w(6) as usize, w(0), at, look)
    }
}

/// Blender's Object Info > Random of an object's name, as the renderers have it.
///
/// ```
/// let r = kiln_mat::object_random("Rock");
/// assert!((0.0..1.0).contains(&r) && r != kiln_mat::object_random("Rock.001"));
/// ```
pub fn object_random(name: &str) -> f32 {
    let k = name.bytes().fold(0u32, |i, c| i.wrapping_mul(37).wrapping_add(u32::from(c)));
    hash([k, 0, 0, 0], 2) as f32 / u32::MAX as f32
}

const REGS: usize = 24;
/// The bump's number among the outputs.
const BUMP: usize = 4;
const EMIT: usize = 5;
const TRANSMISSION: usize = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct V([f32; 4]);

impl V {
    fn all(x: f32) -> V {
        V([x; 4])
    }
    fn of(v: [f32; 3]) -> V {
        V([v[0], v[1], v[2], 0.0])
    }
    fn map(self, f: impl Fn(f32) -> f32) -> V {
        V(self.0.map(f))
    }
    fn zip(self, o: V, f: impl Fn(f32, f32) -> f32) -> V {
        V(from_fn(|i| f(self.0[i], o.0[i])))
    }
    fn x(self) -> f32 {
        self.0[0]
    }
    fn xyz(self) -> V {
        V([self.0[0], self.0[1], self.0[2], 0.0])
    }
    /// Without the axes a texture of `dim` dimensions does not have.
    fn cut(self, dim: usize) -> V {
        V(from_fn(|i| if i < dim { self.0[i] } else { 0.0 }))
    }
    fn dot(self, o: V) -> f32 {
        (0..4).map(|i| self.0[i] * o.0[i]).sum()
    }
    fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    /// The direction, or 0.
    fn dir(self) -> V {
        let l = self.len();
        if l == 0.0 {
            V::default()
        } else {
            self * (1.0 / l)
        }
    }
    fn cross(self, o: V) -> V {
        let (a, b) = (self.0, o.0);
        V([a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0], 0.0])
    }
}
impl Add for V {
    type Output = V;
    fn add(self, o: V) -> V {
        self.zip(o, |a, b| a + b)
    }
}
impl Sub for V {
    type Output = V;
    fn sub(self, o: V) -> V {
        self.zip(o, |a, b| a - b)
    }
}
impl Mul for V {
    type Output = V;
    fn mul(self, o: V) -> V {
        self.zip(o, |a, b| a * b)
    }
}
impl Mul<f32> for V {
    type Output = V;
    fn mul(self, k: f32) -> V {
        self.map(|a| a * k)
    }
}
impl Neg for V {
    type Output = V;
    fn neg(self) -> V {
        self.map(|a| -a)
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn vmix(a: V, b: V, t: f32) -> V {
    a.zip(b, |a, b| mix(a, b, t))
}
fn sat(x: f32) -> f32 {
    x.max(0.0).min(1.0)
}
fn div(a: f32, b: f32) -> f32 {
    if b != 0.0 {
        a / b
    } else {
        0.0
    }
}

// ---- hashes ----
fn last(mut a: u32, mut b: u32, mut c: u32) -> u32 {
    let turn = |x: &mut u32, y: u32, k: u32| *x = (*x ^ y).wrapping_sub(y.rotate_left(k));
    turn(&mut c, b, 14);
    turn(&mut a, c, 11);
    turn(&mut b, a, 25);
    turn(&mut c, b, 16);
    turn(&mut a, c, 4);
    turn(&mut b, a, 14);
    turn(&mut c, b, 24);
    c
}
/// Jenkins lookup3 of the first `n` words.
fn hash(k: [u32; 4], n: usize) -> u32 {
    let s = 0xdead_beef_u32.wrapping_add((n as u32) << 2).wrapping_add(13);
    let (mut a, mut b, mut c) = (s, s, s);
    a = a.wrapping_add(k[0]);
    if n > 1 {
        b = b.wrapping_add(k[1]);
    }
    if n > 2 {
        c = c.wrapping_add(k[2]);
    }
    if n == 4 {
        let turn = |x: &mut u32, y: u32, k: u32| *x = x.wrapping_sub(y) ^ y.rotate_left(k);
        turn(&mut a, c, 4);
        c = c.wrapping_add(b);
        turn(&mut b, a, 6);
        a = a.wrapping_add(c);
        turn(&mut c, b, 8);
        b = b.wrapping_add(a);
        turn(&mut a, c, 16);
        c = c.wrapping_add(b);
        turn(&mut b, a, 19);
        a = a.wrapping_add(c);
        turn(&mut c, b, 4);
        b = b.wrapping_add(a);
        a = a.wrapping_add(k[3]);
    }
    last(a, b, c)
}
fn hashf(k: [f32; 4], n: usize) -> f32 {
    hash(k.map(f32::to_bits), n) as f32 / 4_294_967_295.0
}
fn hash3(k: [f32; 4], n: usize) -> [f32; 3] {
    let [x, y, z, w] = k;
    from_fn(|i| {
        let e = i as f32;
        let a = match (i, n) {
            (0, _) => return hashf(k, n),
            (_, 1) => [x, e, 0.0, 0.0],
            (_, 2) => [x, y, e, 0.0],
            (_, 3) => [x, y, z, e],
            (1, _) => [z, x, w, y],
            _ => [w, z, y, x],
        };
        hashf(a, (n + 1).min(4))
    })
}
/// Integer cell hash of Voronoi.
fn cell(v: [i32; 4], dim: usize, color: bool) -> V {
    const S: f32 = 1.0 / 2_147_483_647.0;
    let mut u = v.map(|x| (x as u32).wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
    let stir = |u: &mut [u32; 4], i: usize, a: usize, b: usize| u[i] = u[i].wrapping_add(u[a].wrapping_mul(u[b]));
    let fold = |u: &mut [u32; 4]| *u = u.map(|x| x ^ ((x as i32) >> 16) as u32);
    let out = |x: u32| (x & 0x7fff_ffff) as f32 * S;
    match dim {
        1 => {
            let k = [v[0] as f32, 0.0, 0.0, 0.0];
            if color {
                V::of(hash3(k, 1))
            } else {
                V([hashf(k, 1), 0.0, 0.0, 0.0])
            }
        }
        4 => {
            let round = |u: &mut [u32; 4]| {
                stir(u, 0, 1, 3);
                stir(u, 1, 2, 0);
                stir(u, 2, 0, 1);
                stir(u, 3, 1, 2);
            };
            round(&mut u);
            fold(&mut u);
            round(&mut u);
            V(u.map(out))
        }
        2 if !color => {
            let round = |u: &mut [u32; 4]| {
                u[0] = u[0].wrapping_add(u[1].wrapping_mul(1_664_525));
                u[1] = u[1].wrapping_add(u[0].wrapping_mul(1_664_525));
            };
            round(&mut u);
            fold(&mut u);
            round(&mut u);
            V([out(u[0]), out(u[1]), 0.0, 0.0])
        }
        _ => {
            if dim == 2 {
                u[2] = 1_013_904_223;
            }
            let round = |u: &mut [u32; 4]| {
                stir(u, 0, 1, 2);
                stir(u, 1, 2, 0);
                stir(u, 2, 0, 1);
            };
            round(&mut u);
            fold(&mut u);
            round(&mut u);
            V::of([out(u[0]), out(u[1]), out(u[2])])
        }
    }
}

// ---- Perlin noise, dimension 1 to 4 ----
fn grad(h: u32, [x, y, z, w]: [f32; 4], dim: usize) -> f32 {
    let neg = |v: f32, c: u32| if h & c != 0 { -v } else { v };
    match dim {
        1 => neg(1.0 + (h & 7) as f32, 8) * x,
        2 => {
            let (u, v) = if h & 7 < 4 { (x, y) } else { (y, x) };
            neg(u, 1) + neg(2.0 * v, 2)
        }
        3 => {
            let h = h & 15;
            let vt = if h == 12 || h == 14 { x } else { z };
            neg(if h < 8 { x } else { y }, 1) + neg(if h < 4 { y } else { vt }, 2)
        }
        _ => {
            let h = h & 31;
            neg(if h < 24 { x } else { y }, 1) + neg(if h < 16 { y } else { z }, 2) + neg(if h < 8 { z } else { w }, 4)
        }
    }
}
fn snoise(p: V, dim: usize) -> f32 {
    // the remainder is slow, and below that number it is `x` itself
    let near = |x: f32| if x.abs() < 100_000.0 { x + 0.0 } else { x % 100_000.0 + if x.abs() >= 1_000_000.0 { 0.5 } else { 0.0 } };
    let p = p.map(near).cut(dim).0;
    let fl = p.map(f32::floor);
    let c = fl.map(|x| x as i32 as u32);
    let f: [f32; 4] = from_fn(|i| p[i] - fl[i]);
    let t = f.map(|f| f * f * f * (f * (f * 6.0 - 15.0) + 10.0));
    let mut r = 0.0;
    for i in 0..1u32 << dim {
        let o: [u32; 4] = from_fn(|k| (i >> k) & 1);
        let w: f32 = (0..dim).map(|k| if o[k] != 0 { t[k] } else { 1.0 - t[k] }).product();
        let h = hash(from_fn(|k| c[k].wrapping_add(o[k])), dim);
        r += w * grad(h, from_fn(|k| f[k] - o[k] as f32), dim);
    }
    r * [0.25, 0.6616, 0.982, 0.8344][dim - 1]
}

struct Octaves {
    /// 0 fbm, 1 multifractal, 2 hybrid, 3 ridged, 4 hetero terrain
    kind: u32,
    norm: bool,
    detail: f32,
    rough: f32,
    lac: f32,
    offset: f32,
    gain: f32,
}
fn fractal(p0: V, dim: usize, o: &Octaves) -> f32 {
    let oct = (o.detail as i32).clamp(0, 15);
    let rmd = o.detail - o.detail.floor();
    let turns = oct + if rmd != 0.0 && o.kind != 3 { 2 } else { 1 };
    let mut p = p0;
    let mut value = if o.kind == 1 { 1.0 } else { 0.0f32 };
    let (mut pwr, mut maxamp, mut weight, mut fscale) = (1.0f32, 0.0f32, 1.0f32, 1.0f32);
    for i in 0..turns {
        // the last turn counts by the fraction of `detail`
        let k = if i > oct { rmd } else { 1.0 };
        let n = snoise(p, dim);
        match o.kind {
            0 => {
                let (sum, m) = (value + n * pwr, maxamp + pwr);
                if i > oct {
                    value = if o.norm { mix(0.5 * value / maxamp + 0.5, 0.5 * sum / m + 0.5, rmd) } else { mix(value, sum, rmd) };
                } else {
                    value = if o.norm && i == turns - 1 { 0.5 * sum / m + 0.5 } else { sum };
                    maxamp = m;
                }
            }
            1 => value *= k * pwr * n + 1.0,
            2 => {
                weight = if weight > 0.001 { weight.min(1.0) } else { 0.0 };
                let signal = (n + o.offset) * pwr;
                value += k * weight * signal;
                weight *= o.gain * signal;
            }
            3 => {
                let s = o.offset - n.abs();
                let signal = s * s * weight;
                value += signal * pwr;
                weight = sat(signal * o.gain);
            }
            _ if i == 0 => value = o.offset + n,
            _ => value += k * ((n + o.offset) * pwr * value),
        }
        pwr *= o.rough;
        fscale *= o.lac;
        p = if o.kind == 0 { p0 * fscale } else { p * o.lac };
    }
    value
}
fn noise_off(seed: f32, dim: usize) -> V {
    let n = if dim == 1 { 1 } else { 2 };
    V(from_fn(|i| if i < dim { 100.0 + hashf([seed, i as f32, 0.0, 0.0], n) * 100.0 } else { 0.0 }))
}
/// w = factor, xyz = colour (only when asked for).
fn noise_tex(mut p: V, dim: usize, color: bool, distort: f32, o: &Octaves) -> V {
    if distort != 0.0 {
        let d = V(from_fn(|i| if i < dim { snoise(p + noise_off(i as f32, dim), dim) } else { 0.0 }));
        p = p + d * distort;
    }
    let s0 = if dim == 1 { 0.0 } else { dim as f32 - 1.0 };
    let v: [f32; 3] = from_fn(|i| match i {
        0 => fractal(p, dim, o),
        _ if color => fractal(p + noise_off(s0 + i as f32, dim), dim, o),
        _ => 0.0,
    });
    V([v[0], v[1], v[2], v[0]])
}

// ---- Voronoi, dimension 1 to 4 ----
#[derive(Clone, Copy)]
struct Vor {
    dim: usize,
    /// 0 F1, 1 F2, 2 smooth F1, 3 distance to edge, 4 n-sphere radius
    feature: u32,
    metric: u32,
    smooth: f32,
    exp: f32,
    rnd: f32,
}
fn far(a: V, b: V, metric: u32, e: f32, bound: bool) -> f32 {
    let d = (a - b).map(f32::abs);
    match metric {
        0 if bound => d.dot(d),
        0 => d.len(),
        1 => d.0.iter().sum(),
        2 => d.0.iter().fold(0.0, |a, b| a.max(*b)),
        _ => {
            let s: f32 = d.0.iter().map(|x| x.powf(e)).sum();
            if bound {
                s
            } else {
                s.powf(1.0 / e)
            }
        }
    }
}
fn octave(co: V, q: &Vor) -> (f32, V, V) {
    let cf = co.map(f32::floor);
    let lp = co - cf;
    let c = cf.0.map(|x| x as i32);
    let soft = q.feature == 2;
    let r = if soft { 2 } else { 1i32 };
    let w = 2 * r + 1;
    let cells = w.pow(q.dim as u32);
    let step = |i: i32| -> [i32; 4] { from_fn(|k| if k < q.dim { i / w.pow(k as u32) % w - r } else { 0 }) };
    let plus = |a: [i32; 4], b: [i32; 4]| -> [i32; 4] { from_fn(|k| a[k].wrapping_add(b[k])) };
    let spot = |at: [i32; 4]| V(at.map(|x| x as f32)) + cell(plus(c, at), q.dim, false) * q.rnd;
    let mut best = [(f32::MAX, [0; 4], V::default()); 2];
    let (mut dist, mut color, mut pos) = (0.0f32, V::default(), V::default());
    for i in 0..cells {
        let off = step(i);
        let pp = spot(off);
        let metric = if q.feature >= 3 { 0 } else { q.metric };
        let dp = far(pp, lp, metric, q.exp, q.feature != 1 && !soft);
        if soft {
            let hx = sat(0.5 + 0.5 * (dist - dp) / q.smooth);
            let h = if i == 0 { 1.0 } else { hx * hx * (3.0 - 2.0 * hx) };
            let k = q.smooth * h * (1.0 - h);
            dist = mix(dist, dp, h) - k;
            let k = V::all(k / (1.0 + 3.0 * q.smooth));
            color = vmix(color, cell(plus(c, off), q.dim, true), h) - k;
            pos = vmix(pos, pp, h) - k;
        } else if dp < best[0].0 {
            best = [(dp, off, pp), best[0]];
        } else if dp < best[1].0 {
            best[1] = (dp, off, pp);
        }
    }
    let (_, o1, p1) = best[0];
    match q.feature {
        0 | 1 => {
            let b = best[q.feature as usize];
            dist = if q.feature == 1 { b.0 } else { far(p1, lp, q.metric, q.exp, false) };
            color = cell(plus(c, b.1), q.dim, true);
            pos = b.2;
        }
        3 | 4 => {
            let mut md = f32::MAX;
            for i in 0..cells {
                let off = step(i);
                if q.feature == 3 {
                    let (vp, vc) = (spot(off) - lp, p1 - lp);
                    let pe = vp - vc;
                    let l2 = pe.dot(pe);
                    if l2 > 0.0001 {
                        md = md.min(((vc + vp) * 0.5).dot(pe * (1.0 / l2.sqrt())));
                    }
                } else if off != [0; 4] {
                    let d = p1 - spot(plus(off, o1));
                    md = md.min(d.dot(d));
                }
            }
            dist = if q.feature == 3 { md } else { md.sqrt() * 0.5 };
        }
        _ => {}
    }
    if q.feature <= 2 {
        pos = pos + cf;
    }
    (dist, color, pos)
}
/// w = distance or radius; xyz = colour, or position when asked for.
fn voronoi(p: V, mut q: Vor, norm: bool, want_pos: bool, scale: f32, [detail, rough, lac]: [f32; 3]) -> V {
    let mut detail = detail.max(0.0).min(15.0);
    let rough = sat(rough);
    q.rnd = sat(q.rnd);
    q.smooth = (q.smooth * 0.5).max(0.0).min(0.5);
    if q.feature == 2 && q.smooth == 0.0 {
        q.feature = 0;
    }
    let (ball, edge) = (q.feature == 4, q.feature == 3);
    if ball {
        detail = 0.0;
    }
    let half = 0.5 + 0.5 * q.rnd;
    let maxd = if edge {
        half
    } else {
        far(V::default(), V::all(half).cut(q.dim), q.metric, q.exp, false) * if q.feature == 1 { 2.0 } else { 1.0 }
    };
    let (mut amp, mut s) = (1.0f32, 1.0f32);
    let mut maxa = if edge { maxd } else { 0.0 };
    let (mut dist, mut color, mut pos) = (if edge { 8.0f32 } else { 0.0 }, V::default(), V::default());
    let zero = detail == 0.0 || rough == 0.0;
    let rem = detail - detail.floor();
    let n = if zero { 1 } else { (detail as i32).clamp(0, 15) + 1 };
    for i in 0..n + i32::from(!zero && rem > 0.0) {
        let v = octave(p * s, &q);
        let k = if i < n { 1.0 } else { rem };
        if edge {
            maxa = mix(maxa, mix(maxa, maxd / s, amp), k);
            dist = mix(dist, dist.min(mix(dist, dist.min(v.0 / s), amp)), k);
        } else {
            maxa += amp * k;
            dist += v.0 * amp * k;
            color = color + v.1 * (amp * k);
            pos = vmix(pos, vmix(pos, v.2 * (1.0 / s), amp), k);
        }
        s *= lac;
        amp *= rough;
    }
    if norm && !ball {
        dist /= if edge { maxa } else { maxa * maxd };
        color = color * (1.0 / maxa);
    }
    let v = if !want_pos {
        color
    } else if scale != 0.0 {
        pos * (1.0 / scale)
    } else {
        V::default()
    };
    V([v.0[0], v.0[1], v.0[2], dist])
}

/// Blender's Voronoi texture in 3D, as its nodes have it.
#[derive(Clone, Copy, Debug)]
pub struct Voronoi {
    /// 0 F1, 1 F2, 2 smooth F1, 3 distance to edge.
    pub feature: u32,
    /// 0 Euclidean, 1 Manhattan, 2 Chebychev, 3 Minkowski.
    pub metric: u32,
    pub scale: f32,
    pub detail: f32,
    pub rough: f32,
    pub lac: f32,
    pub smooth: f32,
    pub exp: f32,
    pub random: f32,
}

impl Voronoi {
    /// Distance, colour and position at `p`.
    ///
    /// ```
    /// let v = kiln_mat::Voronoi { feature: 0, metric: 0, scale: 5.0, detail: 0.0, rough: 0.5, lac: 2.0, smooth: 1.0, exp: 0.5, random: 0.0 };
    /// // no randomness: the points stand on the corners of the cells
    /// let (d, _, pos) = v.at([0.2, 0.0, 0.05]);
    /// assert!((d - 0.25).abs() < 1e-5 && pos[0].abs() < 1.0);
    /// ```
    pub fn at(&self, p: [f32; 3]) -> (f32, [f32; 3], [f32; 3]) {
        let q = Vor {
            dim: 3,
            feature: self.feature,
            metric: self.metric,
            smooth: self.smooth,
            exp: self.exp,
            rnd: self.random,
        };
        let p = V([p[0], p[1], p[2], 0.0]) * self.scale;
        let o = [self.detail, self.rough, self.lac];
        let xyz = |v: V| [v.0[0], v.0[1], v.0[2]];
        let c = voronoi(p, q, false, false, self.scale, o);
        let at = voronoi(p, q, false, true, self.scale, o);
        (c.0[3], xyz(c), xyz(at))
    }
}

// ---- the other textures ----
fn wave(p: V, mode: u32, distort: f32, [detail, dscale, rough, phase]: [f32; 4]) -> f32 {
    let p = p.map(|x| (x + 0.000_001) * 0.999_999).xyz();
    let [x, y, z, _] = p.0;
    let dir = (mode >> 1 & 3) as usize;
    let mut n = if mode & 1 == 0 {
        if dir < 3 {
            p.0[dir] * 20.0
        } else {
            (x + y + z) * 10.0
        }
    } else {
        V(from_fn(|i| if i == dir { 0.0 } else { p.0[i] })).len() * 20.0
    };
    n += phase;
    if distort != 0.0 {
        let o = Octaves { kind: 0, norm: true, detail: detail.max(0.0).min(15.0), rough, lac: 2.0, offset: 0.0, gain: 0.0 };
        n += distort * (fractal(p * dscale, 3, &o) * 2.0 - 1.0);
    }
    let t = n / TAU;
    match mode >> 3 & 3 {
        0 => 0.5 + 0.5 * (n - FRAC_PI_2).sin(),
        1 => t - t.floor(),
        _ => (t - (t + 0.5).floor()).abs() * 2.0,
    }
}
fn magic(p: V, depth: u32, mut d: f32) -> V {
    let [a, b, c, _] = p.map(|x| x % TAU).0;
    let mut x = ((a + b + c) * 5.0).sin();
    let mut y = ((-a + b - c) * 5.0).cos();
    let mut z = -((-a - b + c) * 5.0).cos();
    if depth > 0 {
        x *= d;
        y *= d;
        z *= d;
        y = -(x - y + z).cos() * d;
    }
    if depth > 1 {
        x = (x - y - z).cos() * d;
    }
    if depth > 2 {
        z = (-x - y - z).sin() * d;
    }
    if depth > 3 {
        x = -(-x + y - z).cos() * d;
    }
    if depth > 4 {
        y = -(-x + y + z).sin() * d;
    }
    if depth > 5 {
        y = -(-x + y + z).cos() * d;
    }
    if depth > 6 {
        x = (x + y + z).cos() * d;
    }
    if depth > 7 {
        z = (x + y - z).sin() * d;
    }
    if depth > 8 {
        x = -(-x - y + z).cos() * d;
    }
    if depth > 9 {
        y = -(x - y + z).sin() * d;
    }
    if d != 0.0 {
        d *= 2.0;
        x /= d;
        y /= d;
        z /= d;
    }
    let c = [0.5 - x, 0.5 - y, 0.5 - z];
    V([c[0], c[1], c[2], (c[0] + c[1] + c[2]) / 3.0])
}
fn gradient(p: V, kind: u32) -> f32 {
    let [x, y, ..] = p.0;
    match kind {
        0 => x,
        1 => x.max(0.0) * x.max(0.0),
        2 => sat(x) * sat(x) * (3.0 - 2.0 * sat(x)),
        3 => (x + y) * 0.5,
        4 => y.atan2(x) / TAU + 0.5,
        _ => {
            let r = (0.999_999 - p.xyz().len()).max(0.0);
            if kind == 5 {
                r * r
            } else {
                r
            }
        }
    }
}
fn checker(p: V) -> f32 {
    let i = p.map(|x| ((x + 0.000_001) * 0.999_999).floor()).0.map(|x| (x as i32).unsigned_abs() % 2);
    f32::from(u8::from((i[0] == i[1]) == (i[2] != 0)))
}
/// Tint and mortar.
fn brick(p: V, mode: u32, size: f32, [smooth, bias, mut bw, rh, offs, squash]: [f32; 6]) -> (f32, f32) {
    let (ofreq, sfreq) = (mode & 15, mode >> 4);
    let row = (p.0[1] / rh).floor() as i32;
    let mut offset = 0.0;
    if ofreq != 0 && sfreq != 0 {
        let ar = row.unsigned_abs();
        bw *= if ar.is_multiple_of(sfreq) { squash } else { 1.0 };
        offset = if ar.is_multiple_of(ofreq) { bw * offs } else { 0.0 };
    }
    let num = ((p.0[0] + offset) / bw).floor() as i32;
    let x = (p.0[0] + offset) - bw * num as f32;
    let y = p.0[1] - rh * row as f32;
    let n = ((row as u32) << 16).wrapping_add(num as u32 & 0xffff);
    let n = n.wrapping_add(1013) & 0x7fff_ffff;
    let n = (n >> 13) ^ n;
    let nn = n.wrapping_mul(n.wrapping_mul(n).wrapping_mul(60493).wrapping_add(19_990_303)).wrapping_add(1_376_312_589);
    let tint = sat(0.5 * ((nn & 0x7fff_ffff) as f32 / 1_073_741_824.0) + bias);
    let md = x.min(y).min((bw - x).min(rh - y));
    let mortar = if md >= size {
        0.0
    } else if smooth == 0.0 {
        1.0
    } else {
        let t = sat((1.0 - md / size) / smooth);
        t * t * (3.0 - 2.0 * t)
    };
    (tint, mortar)
}

// ---- colour ----
fn to_hsv(c: V) -> V {
    let [r, g, b, _] = c.0;
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let d = mx - mn;
    let s = div(d, mx);
    let mut h = 0.0;
    if s != 0.0 {
        let k = [r, g, b].map(|x| (mx - x) / d);
        h = if r == mx {
            k[2] - k[1]
        } else if g == mx {
            2.0 + k[0] - k[2]
        } else {
            4.0 + k[1] - k[0]
        } / 6.0;
        if h < 0.0 {
            h += 1.0;
        }
    }
    V::of([h, s, mx])
}
fn from_hsv(c: V) -> V {
    let [h, s, v, _] = c.0;
    if s == 0.0 {
        return V::of([v; 3]);
    }
    let h = if h == 1.0 { 0.0 } else { h * 6.0 };
    let (i, f) = (h.floor(), h - h.floor());
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    V::of(match i as i32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    })
}
fn blend(mode: u32, a: V, b: V, t: f32) -> V {
    let tm = 1.0 - t;
    let one = V::all(1.0);
    let each = |f: &dyn Fn(f32, f32) -> f32| a.zip(b, f);
    let [ah, as_, av, _] = to_hsv(a).0;
    let [bh, bs, bv, _] = to_hsv(b).0;
    match mode {
        1 => vmix(a, a + b, t),
        2 => vmix(a, a * b, t),
        3 => vmix(a, a - b, t),
        4 => one - (V::all(tm) + (one - b) * t) * (one - a),
        5 => each(&|a, b| if b != 0.0 { tm * a + t * a / b } else { a }),
        6 => each(&|a, b| mix(a, (a - b).abs(), t)),
        7 => each(&|a, b| mix(a, a.min(b), t)),
        8 => each(&|a, b| mix(a, a.max(b), t)),
        9 => each(&|a, b| {
            if a < 0.5 {
                a * (1.0 - t + 2.0 * t * b)
            } else {
                1.0 - (1.0 - t + 2.0 * t * (1.0 - b)) * (1.0 - a)
            }
        }),
        10 => each(&|a, b| {
            let m = 1.0 - t * b;
            if a == 0.0 {
                0.0
            } else if m <= 0.0 {
                1.0
            } else {
                (a / m).min(1.0)
            }
        }),
        11 => each(&|a, b| {
            let m = 1.0 - t + t * b;
            if m <= 0.0 {
                0.0
            } else {
                sat(1.0 - (1.0 - a) / m)
            }
        }),
        12 => each(&|a, b| tm * a + t * ((1.0 - a) * b * a + a * (1.0 - (1.0 - b) * (1.0 - a)))),
        13 => each(&|a, b| a + t * (2.0 * b - 1.0)),
        14 => each(&|a, b| mix(a, a + b - 2.0 * a * b, t).max(0.0)),
        15 if bs != 0.0 => vmix(a, from_hsv(V::of([bh, as_, av])), t),
        16 if as_ != 0.0 => from_hsv(V::of([ah, tm * as_ + t * bs, av])),
        17 => from_hsv(V::of([ah, as_, tm * av + t * bv])),
        18 if bs != 0.0 => vmix(a, from_hsv(V::of([bh, bs, av])), t),
        15 | 16 | 18 => a,
        _ => vmix(a, b, t),
    }
}
fn spow(a: f32, b: f32) -> f32 {
    if b == 0.0 {
        return 1.0;
    }
    if a == 0.0 || (a < 0.0 && b != b.floor()) {
        return 0.0;
    }
    let r = a.abs().max(f32::MIN_POSITIVE).powf(b);
    if a < 0.0 && (b * 0.5).fract() != 0.0 {
        -r
    } else {
        r
    }
}
fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = div((k - (a - b).abs()).max(0.0), k);
    a.min(b) - h * h * h * k * (1.0 / 6.0)
}
fn fresnel(c: f32, eta: f32) -> f32 {
    let c = c.abs();
    let g2 = eta * eta - 1.0 + c * c;
    if g2 <= 0.0 {
        return 1.0;
    }
    let g = g2.sqrt();
    let a = (g - c) / (g + c);
    let b = (c * (g + c) - 1.0) / (c * (g - c) + 1.0);
    0.5 * a * a * (1.0 + b * b)
}
fn map_range(mode: u32, x: V, [a, b, c, d]: [V; 4], steps: f32) -> V {
    let f = (x - a).zip(b - a, div).map(|f| match mode & 3 {
        0 => f,
        1 => div((f * (steps + 1.0)).floor(), steps),
        2 => sat(f) * sat(f) * (3.0 - 2.0 * sat(f)),
        _ => sat(f).powi(3) * (sat(f) * (sat(f) * 6.0 - 15.0) + 10.0),
    });
    let r = c + f * (d - c);
    if mode & 4 != 0 && mode & 3 < 2 {
        return V(from_fn(|i| {
            let (c, d) = (c.0[i], d.0[i]);
            r.0[i].max(c.min(d)).min(c.max(d))
        }));
    }
    r
}

/// Run `count` instructions from word `start` on; gives the outputs by number.
fn run(prog: &Program, start: usize, count: u32, at: &At, look: &Look) -> [V; 17] {
    let word = |i: usize| prog.words.get(i).copied().unwrap_or(0);
    let float = |i: usize| f32::from_bits(word(i));
    let mut r = [V([0.0; 4]); REGS];
    let mut out = [V([0.0; 4]); 17];
    let mut pc = start;
    for _ in 0..count.min(4096) {
        let (w0, imm) = (word(pc), word(pc + 1));
        let (op, dst, mode, na) = (w0 as u8, (w0 >> 8 & 255) as usize, w0 >> 16 & 255, (w0 >> 24) as usize);
        let dst = dst.min(REGS - 1);
        let ap = pc + 2;
        pc = ap + na;
        if op == ops::K {
            let v = [0, 1, 2].map(|i| float(ap + i));
            r[dst] = V([v[0], v[1], v[2], v[0]]);
            continue;
        }
        let arg = |i: usize| {
            let w = word(ap + i);
            if i >= na {
                return V::default();
            }
            if i < 30 && imm >> i & 1 != 0 {
                return V::all(f32::from_bits(w));
            }
            let v = r[(w as usize & 255).min(REGS - 1)];
            match w >> 8 {
                0 => v,
                c => V::all(v.0[(c as usize - 1).min(3)]),
            }
        };
        let (a, b, c) = (arg(0), arg(1), arg(2));
        let x: [f32; 8] = from_fn(|i| arg(3 + i).x());
        let place = |dim: usize| {
            let [px, py, pz, _] = a.0;
            let p = if dim == 1 { V([b.x(), 0.0, 0.0, 0.0]) } else { V([px, py, pz, b.x()]).cut(dim) };
            (dim, p)
        };
        let s = |x: f32| V::all(x);
        let flag = |x: bool| V::all(f32::from(u8::from(x)));
        let v = match op {
            ops::IN => match mode {
                0 => V([at.uv[0], at.uv[1], 0.0, 0.0]),
                1 => V::of(at.gen),
                2 => V::of(at.obj),
                3 => V::of(at.pos),
                // looked at from straight above
                4 | 5 | 7 => V::of(at.normal),
                8 => s(at.rnd),
                9 => V::of(at.place),
                11 => V::of(at.base),
                12 => s(at.metal),
                13 => s(at.rough),
                14 => s(at.alpha),
                15 => V::of(at.emit),
                16 => V::of(at.own_normal),
                _ => V::default(),
            },
            ops::OUT => {
                if let (Some(o), true) = (out.get_mut(mode as usize), a.0.iter().all(|x| x.is_finite())) {
                    *o = a;
                }
                continue;
            }
            ops::ADD => a + b,
            ops::SUB => a - b,
            ops::MUL => a * b,
            ops::DIV => a.zip(b, div),
            ops::MAD => a * b + c,
            ops::POW => a.zip(b, spow),
            ops::LOG => {
                let (a, b) = (a.x(), b.x());
                s(if a > 0.0 && b > 0.0 && b != 1.0 { a.ln() / b.ln() } else { 0.0 })
            }
            ops::SQRT => s(a.x().max(0.0).sqrt()),
            ops::ISQRT => s(if a.x() > 0.0 { 1.0 / a.x().sqrt() } else { 0.0 }),
            ops::ABS => a.map(f32::abs),
            ops::EXP => s(a.x().exp()),
            ops::MIN => a.zip(b, f32::min),
            ops::MAX => a.zip(b, f32::max),
            ops::LT => flag(a.x() < b.x()),
            ops::GT => flag(a.x() > b.x()),
            ops::SIGN => a.map(|x| {
                if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    0.0
                }
            }),
            ops::CMP => flag(a.x() == b.x() || (a.x() - b.x()).abs() <= c.x().max(1e-5)),
            ops::SMIN => s(smin(a.x(), b.x(), c.x())),
            ops::SMAX => s(-smin(-a.x(), -b.x(), c.x())),
            ops::ROUND => a.map(|x| (x + 0.5).floor()),
            ops::FLOOR => a.map(f32::floor),
            ops::CEIL => a.map(f32::ceil),
            ops::TRUNC => a.map(f32::trunc),
            ops::FRACT => a.map(|x| x - x.floor()),
            ops::MOD => a.zip(b, |a, b| if b != 0.0 { a % b } else { 0.0 }),
            ops::FMOD => s(if b.x() != 0.0 { a.x() - (a.x() / b.x()).floor() * b.x() } else { 0.0 }),
            ops::WRAP => V(from_fn(|i| {
                let (a, c, d) = (a.0[i], c.0[i], b.0[i] - c.0[i]);
                if d != 0.0 {
                    a - d * ((a - c) / d).floor()
                } else {
                    c
                }
            })),
            ops::SNAP => a.zip(b, |a, b| div(a, b).floor() * b),
            ops::PINGPONG => {
                let (k, b) = (b.x() * 2.0, b.x());
                let f = div(a.x() - b, k);
                s(if b != 0.0 { ((f - f.floor()) * k - b).abs() } else { 0.0 })
            }
            ops::SIN => a.map(f32::sin),
            ops::COS => a.map(f32::cos),
            ops::TAN => a.map(f32::tan),
            ops::ASIN => s(a.x().clamp(-1.0, 1.0).asin()),
            ops::ACOS => s(a.x().clamp(-1.0, 1.0).acos()),
            ops::ATAN => s(a.x().atan()),
            ops::ATAN2 => s(a.x().atan2(b.x())),
            ops::SINH => s(a.x().sinh()),
            ops::COSH => s(a.x().cosh()),
            ops::TANH => s(a.x().tanh()),
            ops::DOT => s(a.xyz().dot(b.xyz())),
            ops::CROSS => a.cross(b),
            ops::LEN => s(a.xyz().len()),
            ops::DIST => s((a - b).xyz().len()),
            ops::NORM => a.xyz().dir(),
            ops::REFLECT => {
                let m = b.xyz().dir();
                a.xyz() - m * (2.0 * a.xyz().dot(m))
            }
            ops::REFRACT => {
                let (m, a, e) = (b.xyz().dir(), a.xyz(), c.x());
                let d = m.dot(a);
                let k = 1.0 - e * e * (1.0 - d * d);
                if k < 0.0 {
                    V::default()
                } else {
                    a * e - m * (e * d + k.sqrt())
                }
            }
            ops::FACEFWD if c.xyz().dot(b.xyz()) < 0.0 => a,
            ops::FACEFWD => -a,
            ops::PROJECT => b.xyz() * div(a.xyz().dot(b.xyz()), b.xyz().dot(b.xyz())),
            ops::COMB => V::of([a.x(), b.x(), c.x()]),
            ops::MIX => vmix(a, b, c.x()),
            ops::BLEND => blend(mode, a.xyz(), b.xyz(), c.x()),
            ops::HSV => {
                let mut h = to_hsv(a).0;
                h[0] = h[0] + b.x() + 0.5;
                h[0] -= h[0].floor();
                h[1] = sat(h[1] * c.x());
                h[2] *= x[0];
                vmix(a.xyz(), from_hsv(V(h)), x[1]).map(|x| x.max(0.0))
            }
            ops::GAMMA => a.map(|a| {
                if b.x() == 0.0 {
                    1.0
                } else if a > 0.0 {
                    a.powf(b.x())
                } else {
                    a
                }
            }),
            ops::BRICON => a.map(|a| ((1.0 + c.x()) * a + (b.x() - c.x() * 0.5)).max(0.0)),
            ops::INVERT => a.map(|a| mix(a, 1.0 - a, b.x())),
            ops::TOHSV => to_hsv(a),
            ops::FROMHSV => from_hsv(a),
            ops::BW => s(a.dot(V::of([0.212_639, 0.715_168_7, 0.072_192_32]))),
            ops::LUT => {
                // words: table offset (from the program's start), then x min, 1 / range
                let t = start + word(ap + 1) as usize;
                let f = sat((a.x() - float(ap + 2)) * float(ap + 3)) * 255.0;
                let i = (f as usize).min(255);
                let k = if mode != 0 { 0.0 } else { f - i as f32 };
                let row = |i: usize| V::of(from_fn(|c| float(t + i.min(255) * 3 + c)));
                vmix(row(i), row(i + 1), k)
            }
            ops::MAPR => map_range(mode, a, [b, c, arg(3), arg(4)], x[2]),
            ops::MTX => V::of(from_fn(|i| (0..3).map(|k| float(ap + 1 + i * 3 + k) * a.0[k]).sum())),
            ops::VROT => {
                let (p, ax) = (a.xyz(), b.xyz().dir());
                let (sn, cs) = c.x().sin_cos();
                if ax == V::default() {
                    p
                } else {
                    p * cs + ax.cross(p) * sn + ax * (ax.dot(p) * (1.0 - cs))
                }
            }
            ops::NMAP => V::of(at.normal),
            ops::FRESNEL => s(fresnel(1.0, a.x().max(1e-5))),
            ops::FACING => s(0.0),
            ops::NOISE => {
                let (dim, p) = place((mode >> 5) as usize + 1);
                let o = Octaves {
                    kind: mode & 7,
                    norm: mode & 8 != 0,
                    detail: x[0].max(0.0).min(15.0),
                    rough: x[1].max(0.0),
                    lac: x[2],
                    offset: x[4],
                    gain: x[5],
                };
                noise_tex(p * c.x(), dim.min(4), mode & 16 != 0, x[3], &o)
            }
            ops::VORONOI => {
                let (dim, p) = place((mode >> 5) as usize + 1);
                let q = Vor { dim: dim.min(4), feature: mode & 7, metric: mode >> 3 & 3, smooth: x[3], exp: x[4], rnd: x[5] };
                voronoi(p * c.x(), q, imm >> 30 & 1 != 0, imm >> 31 != 0, c.x(), [x[0], x[1], x[2]])
            }
            ops::WAVE => s(wave(a * b.x(), mode, c.x(), [x[0], x[1], x[2], x[3]])),
            ops::MAGIC => magic(a * b.x(), mode, c.x()),
            ops::GRADIENT => s(sat(gradient(a, mode))),
            ops::CHECKER => s(checker(a * b.x())),
            ops::BRICK => {
                let (t, m) = brick(a * b.x(), mode, c.x(), [x[0], x[1], x[2], x[3], x[4], x[5]]);
                V([t, t, t, m])
            }
            ops::WHITE => {
                let (dim, p) = place(mode as usize + 1);
                let c = hash3(p.0, dim.min(4));
                V([c[0], c[1], c[2], hashf(p.0, dim.min(4))])
            }
            ops::IMAGE => {
                let mut uv = [a.0[0], a.0[1]];
                if mode & 1 != 0 {
                    uv = [uv[0].clamp(0.0, 0.99999), 1.0 - (1.0 - uv[1]).clamp(0.0, 0.99999)];
                }
                let w = (ap + 1) as u32;
                let i = prog.image_words.iter().find(|i| i.0 == w);
                i.map_or(s(1.0), |i| V(look(i.1 as usize, uv, mode & 2 != 0)))
            }
            ops::CLAMP => a.zip(b, f32::max).zip(c, f32::min),
            _ => V::default(),
        };
        r[dst] = v.map(|x| if x.is_finite() { x } else { 0.0 });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `tests/cases.txt`: per line a name, a graph that sets `emit`, and points `x y z r g b` as Cycles 5.3.1 renders them
    /// (made by tools/mat_points.py).
    #[test]
    fn as_cycles_computes_them() {
        let mut bad = vec![];
        let mut n = 0;
        for line in include_str!("../tests/cases.txt").lines() {
            let mut f = line.split('\t');
            let (Some(name), Some(src), Some(points)) = (f.next(), f.next(), f.next()) else { panic!("{line}") };
            let mut g = crate::graph(src, &[]).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            g.outs.retain(|o| o.0 == "emit");
            g.outs[0].0 = "base".into();
            let p = crate::compile(&g, &kiln_ir::Material::new(kiln_ir::Id(0), "")).expect(name);
            let v: Vec<f32> = points.split(' ').map(|x| x.parse().expect("number")).collect();
            for q in v.as_chunks::<6>().0 {
                let at = At { obj: [q[0], q[1], q[2]], ..Default::default() };
                let o = run(&p, p.words[6] as usize, p.words[0], &at, &|_, _, _| [1.0; 4])[0].0;
                n += 1;
                // light below 0 is black
                if (0..3).any(|i| (o[i].max(0.0) - q[3 + i]).abs() > 2e-3) {
                    bad.push(format!("{name} at {:?}: {:?}, Cycles {:?}", &q[..3], &o[..3], &q[3..]));
                }
            }
        }
        assert!(n > 400, "{n} points");
        assert!(bad.is_empty(), "{} of {n}\n{}", bad.len(), bad[..bad.len().min(12)].join("\n"));
    }
}

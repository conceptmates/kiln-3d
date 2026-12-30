//! Strands grown on a mesh: fur, hair, whiskers, grass, feather barbs (`strands <obj> ...` lines).
//!
//! The scene only stores how the strands grow ([`Strands`]); [`grow`] turns that into curves over the
//! mesh at rest, the same ones for every renderer (Kiln's own draw them as ribbons on the GPU, the
//! Blender bridge as hair curves). Same input, same strands: nothing here is random at run time.
//!
//! ```
//! use kiln_ir::strands::*;
//! let (p, n, uv) = ([[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]], [[0., 0., 1.]; 4], [[0., 0.]; 4]);
//! let s = Strands { count: 1000, length: 0.1, droop: 0.0, ..Strands::default() };
//! let g = grow(&s, &Skin { positions: &p, normals: &n, uvs: &uv, tris: &[[0, 1, 2], [0, 2, 3]] }, &|_| 1.0);
//! assert_eq!((g.roots.len(), g.points.len()), (1000, 1000 * (g.segs + 1)));
//! let tip = g.points[g.segs];
//! assert!(tip[2] > 0.03 && tip[2] < 0.11, "{tip:?}");
//! ```
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{AssetRef, Id};

type V3 = [f32; 3];

/// Curves that strands follow (`guides=bob.hair`), in the object's space, root first: a hairstyle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Guides {
    /// The points of all curves, one curve after the other.
    pub points: Vec<V3>,
    /// Where each curve ends in `points`.
    pub ends: Vec<u32>,
}

impl Guides {
    /// One more curve.
    pub fn push(&mut self, curve: &[V3]) {
        self.points.extend(curve);
        self.ends.push(self.points.len() as u32);
    }

    /// The curves one by one.
    ///
    /// ```
    /// let mut g = kiln_ir::strands::Guides::default();
    /// g.push(&[[0.0; 3], [0.0, 0.0, 1.0]]);
    /// g.push(&[[1.0, 0.0, 0.0]]);
    /// assert_eq!(g.curves().map(|c| c.len()).collect::<Vec<_>>(), [2, 1]);
    /// ```
    pub fn curves(&self) -> impl Iterator<Item = &[V3]> + '_ {
        let mut from = 0;
        self.ends.iter().map(move |&e| {
            let to = (e as usize).clamp(from, self.points.len());
            &self.points[std::mem::replace(&mut from, to)..to]
        })
    }
}

/// How strands grow on an object's surface (lengths in metres in the scene, whatever the object's scale).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Strands {
    /// Strands over the whole surface (masks take some away).
    pub count: u32,
    pub length: f32,
    /// Full width at the root.
    pub width: f32,
    /// Material; `None` = the object's own. Its base texture is read at the root.
    pub mat: Option<Id>,
    /// Flat blades with a fixed face (grass, barbs) and the plain surface shading of the material, instead of round
    /// hairs with hair shading.
    pub blade: bool,
    /// Grey image over the object's UVs that thins the strands out: white = all of them, black = none.
    pub map: Option<AssetRef>,
    /// A file of curves the strands follow: their length and way come from there, not from `length`, `up`, `lean` and
    /// `droop`.
    pub guides: Option<AssetRef>,
    /// What stands in that file, set by whoever grows the strands (`kiln_io::hair::ready`); never written to a scene.
    #[serde(skip)]
    pub comb: Option<Arc<Guides>>,
    /// Straight pieces per strand, 2..=15.
    pub segs: u32,
    /// Share of the length that varies from strand to strand, 0..1.
    pub length_random: f32,
    /// 0 = along the surface normal, 1 = straight up (grass on a slope).
    pub up: f32,
    /// Combing: added to the unit growth direction, in object space (0,-1,0 lies back along -Y).
    pub lean: V3,
    /// Random tilt of each strand, 0..1.
    pub spread: f32,
    /// How far gravity (object -Z) bends the tip over, 0..2.
    pub droop: f32,
    /// Waviness as a share of the length, 0..1.
    pub frizz: f32,
    /// Radius of the curls (0 = none) and turns along the strand.
    pub curl: f32,
    pub turns: f32,
    /// 0..1: how far strands join into tufts, and the distance between tufts (0 = 5 lengths / 12).
    pub clump: f32,
    pub clump_size: f32,
    /// Share of longer, thinner, lighter guard hairs, 0..1.
    pub guard: f32,
    /// Colour factor at the root and at the tip.
    pub root: f32,
    pub tip: f32,
    /// Brightness difference between strands (and, half as much, between tufts), 0..1.
    pub vary: f32,
    /// Only near this point: `x,y,z,radius` in metres along the object's axes, fading out over the last third.
    pub near: Option<[f32; 4]>,
    /// Only where the surface looks up by at least this much (normal z, 0..1): grass on the ground, not on the sides.
    pub flat_only: f32,
    pub seed: u32,
    /// The parts of the body at rest, set by a step that hands on a body it has already posed (rigs); never written to a
    /// file. The strands grow there and are carried over to the pose ([`grow_posed`]).
    #[serde(skip)]
    pub rest: Vec<Arc<Rest>>,
}

/// One part of a body at rest, with the vertices of the posed part in the same order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rest {
    pub positions: Vec<V3>,
    pub normals: Vec<V3>,
}

impl Default for Strands {
    fn default() -> Self {
        Strands {
            count: 20_000,
            length: 0.05,
            width: 0.0005,
            mat: None,
            blade: false,
            map: None,
            guides: None,
            comb: None,
            segs: 5,
            length_random: 0.3,
            up: 0.0,
            lean: [0.0; 3],
            spread: 0.15,
            droop: 0.2,
            frizz: 0.05,
            curl: 0.0,
            turns: 3.0,
            clump: 0.0,
            clump_size: 0.0,
            guard: 0.0,
            root: 1.0,
            tip: 1.0,
            vary: 0.2,
            near: None,
            flat_only: 0.0,
            seed: 0,
            rest: vec![],
        }
    }
}

/// Triangles of all strands of a scene that 3 GB of GPU memory hold (about 133 bytes each).
pub const MAX_TRIS: u64 = 22_500_000;

impl Strands {
    /// Triangles the strands of this line are drawn with, if no mask takes any away.
    ///
    /// ```
    /// assert_eq!(kiln_ir::strands::Strands { count: 100, segs: 5, ..Default::default() }.tris(), 900);
    /// ```
    pub fn tris(&self) -> u64 {
        u64::from(self.count) * u64::from(2 * self.segs.clamp(2, 15) - 1)
    }

    /// The strands of a copy `k` times the size.
    pub fn scaled(&self, k: f32) -> Strands {
        let mut s = self.clone();
        for v in [&mut s.length, &mut s.width, &mut s.curl, &mut s.clump_size] {
            *v *= k;
        }
        s.near = s.near.map(|n| n.map(|v| v * k));
        s
    }
}

/// Gives copies of objects their strands while there is room for them on the GPU.
///
/// ```
/// use kiln_ir::strands::*;
/// let fur = vec![Strands { count: 1_000_000, segs: 5, ..Strands::default() }];
/// let mut room = Copies::default();
/// assert_eq!(room.take(&fur, 2.0)[0].length, 0.1);
/// assert!(!room.take(&fur, 1.0).is_empty() && room.take(&fur, 1.0).is_empty());
/// assert_eq!(room.full("Cat").unwrap(), "1 copies of 'Cat' have no strands: all together need 3.6 GB of GPU memory, 3 GB is the most (a smaller count= or fewer copies)");
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct Copies {
    tris: u64,
    bald: usize,
}

impl Copies {
    /// Counts the strands `s` already has.
    pub fn of(s: &crate::Scene) -> Copies {
        Copies { tris: s.objects.iter().flat_map(|o| &o.strands).map(Strands::tris).sum(), bald: 0 }
    }

    /// The strands of a copy `k` times the size of its original, or none when they do not fit.
    pub fn take(&mut self, from: &[Strands], k: f32) -> Vec<Strands> {
        self.tris += from.iter().map(Strands::tris).sum::<u64>();
        if self.tris > MAX_TRIS && !from.is_empty() {
            self.bald += 1;
            return vec![];
        }
        from.iter().map(|s| s.scaled(k)).collect()
    }

    /// What to say when some did not fit.
    pub fn full(&self, name: &str) -> Option<String> {
        (self.bald > 0).then(|| {
            let gb = self.tris as f64 * 3.0 / MAX_TRIS as f64;
            format!(
                "{} copies of '{name}' have no strands: all together need {gb:.1} GB of GPU memory, 3 GB is the most (a \
                 smaller count= or fewer copies)",
                self.bald
            )
        })
    }
}

/// The surface strands grow on: a triangle mesh at rest, object space.
#[derive(Clone, Copy, Debug)]
pub struct Skin<'a> {
    pub positions: &'a [V3],
    /// One per position, or empty (face normals).
    pub normals: &'a [V3],
    /// One per position, or empty.
    pub uvs: &'a [[f32; 2]],
    pub tris: &'a [[u32; 3]],
}

/// Where one strand is rooted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Root {
    pub tri: u32,
    /// Weights of the triangle's second and third corner.
    pub bary: [f32; 2],
    pub uv: [f32; 2],
    /// Brightness factor of this strand (`vary`, `guard`).
    pub shade: f32,
    /// Full width at the root.
    pub width: f32,
}

/// Grown strands: `segs + 1` points each, root first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grown {
    pub segs: usize,
    pub roots: Vec<Root>,
    pub points: Vec<V3>,
    /// Length of the object's axes in the scene: points and widths are in the object's space, strands have their shape
    /// in the scene's.
    pub scale: V3,
}

/// Width along a strand relative to its root (`t` = 0 root .. 1 tip): nearly even, then a fine point.
///
/// ```
/// assert_eq!((kiln_ir::strands::taper(0.0), kiln_ir::strands::taper(1.0)), (1.0, 0.0));
/// ```
pub fn taper(t: f32) -> f32 {
    1.0 - t.clamp(0.0, 1.0).powf(3.2)
}

/// Colour factor along a strand.
pub fn ramp(s: &Strands, t: f32) -> f32 {
    s.root + (s.tip - s.root) * smooth(0.0, 0.8, t)
}

impl Skin<'_> {
    /// Surface area.
    pub fn area(&self) -> f64 {
        let p = |i: u32| self.positions[i as usize];
        let one = |t: &[u32; 3]| cross(sub(p(t[1]), p(t[0])), sub(p(t[2]), p(t[0])));
        self.tris.iter().map(|t| 0.5 * f64::from(dot(one(t), one(t))).sqrt()).sum()
    }
}

/// How many of `count` strands each part of an object gets: by surface area.
pub fn share(count: u32, parts: &[Skin]) -> Vec<u32> {
    let a: Vec<f64> = parts.iter().map(Skin::area).collect();
    let all: f64 = a.iter().sum::<f64>().max(1e-30);
    a.iter().map(|a| (f64::from(count) * a / all).round() as u32).collect()
}

/// The ribbons of blades as a mesh, as Kiln's GPU kernel `kernel_kiln_strands` makes them: positions, brightness and
/// triangles. A blade bends over its flat side; a straight one faces anywhere.
pub fn blades(s: &Strands, g: &Grown) -> (Vec<V3>, Vec<f32>, Vec<[u32; 3]>) {
    let (w, segs) = (g.segs + 1, g.segs as u32);
    let size = mean(g.scale);
    let (mut p, mut c, mut f) = (vec![], vec![], vec![]);
    for (i, (r, q)) in g.roots.iter().zip(g.points.chunks_exact(w)).enumerate() {
        let q: Vec<V3> = q.iter().map(|p| std::array::from_fn(|a| p[a] * g.scale[a])).collect();
        let (up, all) = (sub(q[1], q[0]), sub(q[g.segs], q[0]));
        let d = cross(up, all);
        let bent = dot(d, d) / (dot(up, up) * dot(all, all)).max(1e-30);
        let a = ((i as u32).wrapping_mul(2_654_435_769) >> 16) as f32 * (std::f32::consts::TAU / 65536.0);
        let n = unit(up, [0.0, 0.0, 1.0]);
        let u = unit(cross(if n[2].abs() < 0.999 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] }, n), [1.0, 0.0, 0.0]);
        let any = add(add([0.0; 3], u, a.cos()), cross(n, u), a.sin());
        let first = p.len() as u32;
        for k in 0..w {
            let t = k as f32 / segs as f32;
            let dir = unit(sub(q[(k + 1).min(w - 1)], q[k.saturating_sub(1)]), n);
            let side = if bent > 1e-4 { d } else { any };
            let side = unit(add(side, dir, -dot(side, dir)), u);
            let h = 0.5 * r.width * size * taper(t);
            let shade = r.shade * ramp(s, t);
            if k + 1 < w {
                p.extend([add(q[k], side, -h), add(q[k], side, h)]);
                c.extend([shade; 2]);
            } else {
                p.push(q[k]);
                c.push(shade);
            }
        }
        for k in 0..segs {
            let a = first + 2 * k;
            f.push([a, a + 1, a + 2]);
            if k + 1 < segs {
                f.push([a + 1, a + 3, a + 2]);
            }
        }
    }
    p.iter_mut().for_each(|p| (0..3).for_each(|a| p[a] /= g.scale[a]));
    (p, c, f)
}

fn mean(k: V3) -> f32 {
    (k[0] * k[1] * k[2]).cbrt()
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let x = ((x - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
fn add(a: V3, b: V3, k: f32) -> V3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}
fn sub(a: V3, b: V3) -> V3 {
    add(a, b, -1.0)
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: V3, or: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l > 1e-12 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        or
    }
}
/// Two unit vectors across `n`.
fn across(n: V3) -> (V3, V3) {
    let a = if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let u = unit(cross(a, n), [1.0, 0.0, 0.0]);
    (u, cross(n, u))
}
/// 0..1 from two integers (PCG output of a mixed state).
fn rnd(a: u32, b: u32) -> f32 {
    let mut h = a.wrapping_mul(747_796_405).wrapping_add(b.wrapping_mul(2_891_336_453)).wrapping_add(1_403_630_843);
    h = ((h >> ((h >> 28) + 4)) ^ h).wrapping_mul(277_803_737);
    h = (h >> 22) ^ h;
    h = h.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    h = ((h >> ((h >> 28) + 4)) ^ h).wrapping_mul(277_803_737);
    ((h >> 22) ^ h) as f32 / 4_294_967_296.0
}

/// How much a world matrix (rows of columns, as [`crate::Scene::world_matrices`]) stretches each axis of an object.
pub fn stretch(m: &crate::math::Mat4) -> V3 {
    std::array::from_fn(|c| (0..3).map(|r| m[r][c] * m[r][c]).sum::<f64>().sqrt() as f32)
}

/// [`grow`] for an object stretched by `scale` in the scene: length, width and `near=` are metres in the scene, whatever
/// the size of the mesh. The strands come back in the object's own space.
pub fn grow_scaled(s: &Strands, skin: &Skin, scale: V3, density: &(dyn Fn([f32; 2]) -> f32 + Sync)) -> Grown {
    let k = scale.map(|v| v.abs().max(1e-6));
    if k.iter().all(|v| (v - 1.0).abs() < 1e-4) {
        return grow(s, skin, density);
    }
    let positions: Vec<V3> = skin.positions.iter().map(|p| std::array::from_fn(|a| p[a] * k[a])).collect();
    let normals: Vec<V3> = skin
        .normals
        .iter()
        .map(|n| {
            let n: V3 = std::array::from_fn(|a| n[a] / k[a]);
            let l = dot(n, n).sqrt().max(1e-20);
            n.map(|v| v / l)
        })
        .collect();
    let sized = s.comb.as_ref().map(|c| {
        let points = c.points.iter().map(|p| std::array::from_fn(|a| p[a] * k[a])).collect();
        Strands { comb: Some(Arc::new(Guides { points, ends: c.ends.clone() })), ..s.clone() }
    });
    let mut g = grow(sized.as_ref().unwrap_or(s), &Skin { positions: &positions, normals: &normals, ..*skin }, density);

    on_cores(g.points.chunks_mut(16 * PART), |_, c| c.iter_mut().for_each(|p| (0..3).for_each(|a| p[a] /= k[a])));
    g.roots.iter_mut().for_each(|r| r.width /= mean(k));
    g.scale = k;
    g
}

/// [`grow_scaled`] on part `part` of a body that may be posed already: with [`Strands::rest`] the strands grow on the
/// body at rest and are carried over, each with the triangle it stands on. So every pose has the same strands on the same
/// spots of the skin, and `near=`, `up=` and `lean=` mean the body at rest, as for skinned glTF bodies.
pub fn grow_posed(s: &Strands, part: usize, skin: &Skin, scale: V3, density: &(dyn Fn([f32; 2]) -> f32 + Sync)) -> Grown {
    let Some(rest) = at_rest(s, part, skin) else { return grow_scaled(s, skin, scale, density) };
    let mut g = grow_scaled(s, &rest, scale, density);
    let k = scale.map(|v| v.abs().max(1e-6));
    let size = |p: V3| -> V3 { std::array::from_fn(|a| p[a] * k[a]) };
    // Where a strand stands, and the directions of the triangle under it.
    let frame = |pos: &[V3], r: &Root| {
        let [a, b, c] = skin.tris[r.tri as usize].map(|i| size(pos[i as usize]));
        let (e1, e2) = (sub(b, a), sub(c, a));
        let n = unit(cross(e1, e2), [0.0, 0.0, 1.0]);
        let t = unit(e1, across(n).0);
        (add(add(a, e1, r.bary[0]), e2, r.bary[1]), [t, cross(n, t), n])
    };
    let w = g.segs + 1;
    on_cores(g.roots.chunks(PART).zip(g.points.chunks_mut(PART * w)), |_, (roots, points)| {
        for (r, c) in roots.iter().zip(points.chunks_exact_mut(w)) {
            let ((o, from), (to, axes)) = (frame(rest.positions, r), frame(skin.positions, r));
            for p in c {
                let d = sub(size(*p), o);
                let q = (0..3).fold(to, |q, i| add(q, axes[i], dot(d, from[i])));
                *p = std::array::from_fn(|a| q[a] / k[a]);
            }
        }
    });
    g
}

/// Part `part` of the body at rest; `None` when it is not posed or the vertices do not match.
pub fn at_rest<'a>(s: &'a Strands, part: usize, skin: &Skin<'a>) -> Option<Skin<'a>> {
    let r = s.rest.get(part).filter(|r| r.positions.len() == skin.positions.len())?;
    Some(Skin { positions: &r.positions, normals: &r.normals, ..*skin })
}

/// Grow the strands of `s` on `skin`; `density(uv)` 0..1 thins them out (a density map).
pub fn grow(s: &Strands, skin: &Skin, density: &(dyn Fn([f32; 2]) -> f32 + Sync)) -> Grown {
    let segs = s.segs.clamp(2, 15) as usize;
    let at = |i: u32| skin.positions[i as usize];
    let mut cum = Vec::with_capacity(skin.tris.len());
    let mut area = 0.0f64;
    for t in skin.tris {
        let (a, b, c) = (at(t[0]), at(t[1]), at(t[2]));
        let n = cross(sub(b, a), sub(c, a));
        area += 0.5 * f64::from(dot(n, n)).sqrt();
        cum.push(area);
    }
    let mut out = Grown { segs, scale: [1.0; 3], ..Grown::default() };
    if area <= 0.0 || s.count == 0 {
        return out;
    }
    // Roots: even steps through the area, a low-discrepancy pair inside each triangle.
    let seed = s.seed.wrapping_mul(0x9E37_79B9);
    let one = |i: u32, tri: usize| -> Option<(V3, V3, Root)> {
        let (r1, r2) = (0.754_877_7_f64 * f64::from(i), 0.569_840_3_f64 * f64::from(i));
        let (mut b1, mut b2) = ((r1.fract() as f32 + rnd(tri as u32, seed ^ 2)).fract(), (r2.fract() as f32 + rnd(tri as u32, seed ^ 3)).fract());
        if b1 + b2 > 1.0 {
            (b1, b2) = (1.0 - b1, 1.0 - b2);
        }
        let t = skin.tris[tri];
        let uv = if skin.uvs.len() == skin.positions.len() {
            let v = |k: usize| skin.uvs[t[k] as usize];
            [0, 1].map(|k| v(0)[k] * (1.0 - b1 - b2) + v(1)[k] * b1 + v(2)[k] * b2)
        } else {
            [0.0; 2]
        };
        let (chance, mut keep) = (rnd(i, seed ^ 4), density(uv));
        if chance >= keep {
            return None; // the masks below only take more away
        }
        let (a, b, c) = (at(t[0]), at(t[1]), at(t[2]));
        let p = add(add(a, sub(b, a), b1), sub(c, a), b2);
        let face = unit(cross(sub(b, a), sub(c, a)), [0.0, 0.0, 1.0]);
        let n = if skin.normals.len() == skin.positions.len() {
            let v = |k: usize| skin.normals[t[k] as usize];
            unit(add(add(add([0.0; 3], v(0), 1.0 - b1 - b2), v(1), b1), v(2), b2), face)
        } else {
            face
        };
        if let Some([x, y, z, r]) = s.near {
            let d = sub(p, [x, y, z]);
            keep *= 1.0 - smooth(0.67, 1.0, dot(d, d).sqrt() / r.max(1e-6));
        }
        if s.flat_only > 0.0 {
            keep *= smooth(s.flat_only - 0.05, s.flat_only + 0.05, n[2]);
        }
        if chance >= keep {
            return None;
        }
        Some((p, n, Root { tri: tri as u32, bary: [b1, b2], uv, shade: 1.0, width: s.width }))
    };
    let mut parts: Vec<Vec<(V3, V3, Root)>> = vec![vec![]; (s.count as usize).div_ceil(PART)];
    on_cores(parts.iter_mut(), |j, part| {
        let first = (j * PART) as u32;
        // The places go up with the number: from one strand to the next only a step or two through the triangles.
        let place = |i: u32| (f64::from(i) + f64::from(rnd(i, seed ^ 1))) / f64::from(s.count) * area;
        let mut tri = cum.partition_point(|&c| c < place(first));
        for i in first..s.count.min(first.saturating_add(PART as u32)) {
            let u = place(i);
            while tri < cum.len() && cum[tri] < u {
                tri += 1;
            }
            part.extend(one(i, tri.min(skin.tris.len() - 1)));
        }
    });
    let n = parts.iter().map(Vec::len).sum();
    let mut at_root: Vec<(V3, V3)> = Vec::with_capacity(n);
    out.roots.reserve_exact(n);
    for (p, n, r) in parts.into_iter().flatten() {
        at_root.push((p, n));
        out.roots.push(r);
    }
    // Every strand on its own first.
    out.points = vec![[0.0; 3]; n * (segs + 1)];
    let mut len = vec![0.0f32; n];
    let comb = s.comb.as_ref().and_then(|g| Comb::new(g, segs + 1));
    // where along a strand its points stand
    let knots = comb.as_ref().map_or_else(|| (0..=segs).map(|k| k as f32 / segs as f32).collect(), |c| c.knots.clone());
    let step = |c: &mut [V3], i: usize, len: &mut f32, r: &mut Root| {
        let i = i as u32;
        let (p, nrm) = at_root[i as usize];
        let guard = rnd(i, seed ^ 5) < s.guard;
        let mut l = s.length * (1.0 - s.length_random.clamp(0.0, 1.0) * rnd(i, seed ^ 6));
        r.shade = 1.0 + s.vary * (2.0 * rnd(i, seed ^ 7) - 1.0);
        if guard {
            l = s.length * (1.1 + 0.3 * rnd(i, seed ^ 6));
            r.shade *= 1.25;
            r.width *= 0.6;
        }
        // On guides: the share of their length this strand has, and what they make of it.
        let cut = if guard { 1.0 } else { 1.0 - s.length_random.clamp(0.0, 1.0) * rnd(i, seed ^ 6) };
        let teeth = comb.as_ref().map(|c| (c, c.near(p)));
        if let Some((c, t)) = &teeth {
            l = cut * c.length(t);
        }
        *len = l;

        let (u, v) = across(nrm);
        let a = std::f32::consts::TAU * rnd(i, seed ^ 8);
        let tilt = s.spread * rnd(i, seed ^ 9).sqrt();
        let mut d = add(add([0.0; 3], nrm, 1.0 - s.up), [0.0, 0.0, 1.0], s.up);
        let lay = add(add([0.0; 3], u, tilt * a.cos()), v, tilt * a.sin());
        d = add(add(d, s.lean, 1.0), lay, 1.0);
        d = unit(d, nrm);
        let phase = std::f32::consts::TAU * rnd(i, seed ^ 10);
        let wave = [1.0, 2.3].map(|f| (f, std::f32::consts::TAU * rnd(i, seed ^ (11 + f as u32)), std::f32::consts::TAU * rnd(i, seed ^ (15 + f as u32))));
        let mut q = p;
        let mut from = [0.0; 3];
        c[0] = p;
        #[allow(clippy::needless_range_loop)] // k is the place along the strand too
        for k in 1..=segs {
            let t = knots[k];
            let bend = if let Some((c, w)) = &teeth {
                let to = c.at(w, t * cut);
                let way = unit(sub(to, from), nrm);
                (from, q) = (to, add(add(p, to, 1.0), lay, l * t));
                way
            } else {
                let way = unit(add(d, [0.0, 0.0, -1.0], s.droop * t * t), d);
                q = add(q, way, l / segs as f32);
                way
            };
            let (u, v) = across(bend);
            let mut o = q;
            if s.frizz > 0.0 {
                for (f, a, b) in wave {
                    let w = s.frizz * l * t / f;
                    o = add(add(o, u, w * (a + 5.0 * f * t).sin()), v, w * (b + 5.0 * f * t).sin());
                }
            }
            if s.curl > 0.0 {
                let (w, h) = (s.curl * smooth(0.0, 0.35, t), phase + std::f32::consts::TAU * s.turns * t);
                o = add(add(o, u, w * h.cos()), v, w * h.sin());
            }
            c[k] = o;
        }
    };
    let w = segs + 1;
    on_cores(out.points.chunks_mut(PART * w).zip(out.roots.chunks_mut(PART)).zip(len.chunks_mut(PART)), |j, ((p, r), l)| {
        for (k, ((c, r), l)) in p.chunks_exact_mut(w).zip(r).zip(l).enumerate() {
            step(c, j * PART + k, l, r);
        }
    });
    if s.clump > 0.0 && n > 2 {
        let size = match s.clump_size {
            c if c > 0.0 => c,
            _ if comb.is_some() => 0.01, // the locks of a head
            _ => s.length * 5.0 / 12.0,
        };

        clump(&mut out, &at_root, &len, &knots, size, s.clump.min(1.0), s.vary * 0.5, seed ^ 21, comb.is_some());
        clump(&mut out, &at_root, &len, &knots, size / 2.6, 0.5 * s.clump.min(1.0), 0.0, seed ^ 22, comb.is_some());
    }
    out
}

/// Guide curves ready for use: as many points each as a strand has, from the root on, found by where they stand.
/// The points stand closer where the guides bend, so a few straight pieces lie well on a head.
struct Comb {
    w: usize,
    /// Where along a strand its points stand, 0..1.
    knots: Vec<f32>,
    /// From the root of each curve.
    points: Vec<V3>,
    len: Vec<f32>,
    roots: Vec<V3>,
    size: f32,
    cells: std::collections::HashMap<(i32, i32, i32), Vec<u32>, std::hash::BuildHasherDefault<Mix>>,
}

/// So many guides shape one strand at most: which, and how much each.
type Teeth = [(u32, f32); 5];

impl Comb {
    fn new(g: &Guides, w: usize) -> Option<Comb> {
        let mut c = Comb { w, knots: knots(g, w - 1), points: vec![], len: vec![], roots: vec![], size: 0.0, cells: Default::default() };
        for curve in g.curves().filter(|c| c.len() > 1 && c.iter().flatten().all(|v| v.is_finite())) {
            let mut way = vec![0.0f32];
            for k in 1..curve.len() {
                let d = sub(curve[k], curve[k - 1]);
                way.push(way[k - 1] + dot(d, d).sqrt());
            }
            let l = way[curve.len() - 1];
            if l <= 0.0 {
                continue;
            }
            let mut k = 0;
            for x in &c.knots {
                let x = l * x;
                while k + 2 < curve.len() && way[k + 1] < x {
                    k += 1;
                }
                let part = ((x - way[k]) / (way[k + 1] - way[k]).max(1e-20)).clamp(0.0, 1.0);
                c.points.push(sub(add(curve[k], sub(curve[k + 1], curve[k]), part), curve[0]));
            }
            c.len.push(l);
            c.roots.push(curve[0]);
        }
        let first = *c.roots.first()?;
        let end = |f: fn(f32, f32) -> f32| c.roots.iter().fold(first, |a, r| std::array::from_fn(|k| f(a[k], r[k])));
        let box_ = sub(end(f32::max), end(f32::min));
        c.size = (dot(box_, box_).sqrt() / (c.roots.len() as f32).sqrt()).max(1e-6);
        for (i, r) in c.roots.iter().enumerate() {
            c.cells.entry(cell(*r, c.size)).or_default().push(i as u32);
        }
        Some(c)
    }

    /// The guides around `p`, the nearest first. One that runs quite another way than the nearest has no say: hair falls
    /// to one side of a parting or to the other.
    fn near(&self, p: V3) -> Teeth {
        const N: usize = 5;
        let mut best = [(f32::MAX, u32::MAX); N];
        let take = |i: u32, best: &mut [(f32, u32); N]| {
            let d = sub(self.roots[i as usize], p);
            let d = dot(d, d);
            if d < best[N - 1].0 {
                let at = best.partition_point(|b| b.0 <= d);
                best[at..].rotate_right(1);
                best[at] = (d, i);
            }
        };
        let (x, y, z) = cell(p, self.size);
        for r in 0..=8i32 {
            for a in -r..=r {
                for b in -r..=r {
                    let rim = a.abs() == r || b.abs() == r;
                    for c in (-r..=r).step_by(if rim { 1 } else { (2 * r).max(1) as usize }) {
                        self.cells.get(&(x + a, y + b, z + c)).into_iter().flatten().for_each(|i| take(*i, &mut best));
                    }
                }
            }
            if best[N - 1].0.sqrt() <= r as f32 * self.size || (r > 2 && best[0].0 < f32::MAX) {
                break;
            }
        }
        if best[0].1 == u32::MAX {
            (0..self.roots.len() as u32).for_each(|i| take(i, &mut best));
        }
        let n = best.partition_point(|b| b.1 != u32::MAX);
        let mut t = [(0, 0.0); N];
        let far = if n > 1 { best[n - 1].0.sqrt() * if n < N { 1.5 } else { 1.0 } } else { 1.0 };
        // from the second point on: long hair hangs down from both sides of a parting, but gets there another way
        let way = |i: u32| &self.points[i as usize * self.w + 2.min(self.w - 1)..(i as usize + 1) * self.w];
        let alike = |a: u32, b: u32| way(a).iter().zip(way(b)).map(|(p, q)| dot(unit(*p, [0.0; 3]), unit(*q, [0.0; 3]))).fold(1.0, f32::min);
        let mut all = 0.0;
        for (k, (d, i)) in best[..n].iter().enumerate() {
            let d = d.sqrt().max(1e-3 * self.size);
            let mut w = ((far - d).max(0.0) / (far * d)).powi(2);
            if k == 0 {
                w = w.max(1e-12);
            } else {
                w *= smooth(0.0, 0.7, alike(*i, best[0].1));
            }
            t[k] = (*i, w);
            all += w;
        }
        t.map(|(i, w)| (i, w / all))
    }

    fn length(&self, t: &Teeth) -> f32 {
        t.iter().map(|(i, w)| w * self.len[*i as usize]).sum()
    }

    /// How far from its root a strand is after the share `x` of the guides.
    fn at(&self, t: &Teeth, x: f32) -> V3 {
        let k = self.knots.partition_point(|k| *k <= x).clamp(1, self.w - 1) - 1;
        let part = ((x - self.knots[k]) / (self.knots[k + 1] - self.knots[k])).clamp(0.0, 1.0);
        t.iter().filter(|t| t.1 > 0.0).fold([0.0; 3], |q, (i, w)| {
            let g = &self.points[*i as usize * self.w + k..][..2];
            add(q, add(g[0], sub(g[1], g[0]), part), *w)
        })
    }
}

/// Where `segs` straight pieces should meet to follow curves like these. Of all the ways to choose, the one that strays
/// least from them, a miss near the root counting more: there hair lies close to the skin and would run under it.
fn knots(g: &Guides, segs: usize) -> Vec<f32> {
    const N: usize = 64;
    let at: [f32; N + 1] = std::array::from_fn(|i| (i as f32 / N as f32).powf(1.5));
    let all: Vec<&[V3]> = g.curves().filter(|c| c.len() > 1 && c.iter().flatten().all(|v| v.is_finite())).collect();
    // some of the curves, each as points at these shares of its length, as if it were 1 long
    let some: Vec<[V3; N + 1]> = all
        .iter()
        .step_by(all.len().div_ceil(96).max(1))
        .filter_map(|c| {
            let mut way = vec![0.0f32];
            for p in c.windows(2) {
                let d = sub(p[1], p[0]);
                way.push(way[way.len() - 1] + dot(d, d).sqrt());
            }
            let l = way[c.len() - 1];
            (l > 0.0).then(|| {
                at.map(|x| {
                    let k = way.partition_point(|w| *w <= x * l).clamp(1, c.len() - 1) - 1;
                    let p = add(c[k], sub(c[k + 1], c[k]), ((x * l - way[k]) / (way[k + 1] - way[k]).max(1e-20)).clamp(0.0, 1.0));
                    sub(p, c[0]).map(|v| v / l)
                })
            })
        })
        .collect();
    // How far one straight piece from i to j strays from them; of equally good ways the even one.
    let miss = |i: usize, j: usize| {
        let long = at[j] - at[i];
        let mut sum = 1e-6 * long * long;
        for c in &some {
            let d = sub(c[j], c[i]);
            for k in i + 1..j {
                let e = sub(c[k], add(c[i], d, (at[k] - at[i]) / long));
                sum += dot(e, e) / (0.001 + 0.01 * at[k].sqrt()).powi(2);
            }
        }
        sum
    };
    // best[j]: the least from the root to j in so many pieces, and where each of them began
    let mut best: Vec<(f32, Vec<usize>)> = (0..=N).map(|j| (if j == 0 { 0.0 } else { f32::MAX }, vec![])).collect();
    let cost: Vec<Vec<f32>> = (0..=N).map(|j| (0..j).map(|i| miss(i, j)).collect()).collect();
    for _ in 0..segs {
        best = (0..=N)
            .map(|j| {
                let Some(i) = (0..j).filter(|i| best[*i].0 < f32::MAX).min_by(|a, b| (best[*a].0 + cost[j][*a]).total_cmp(&(best[*b].0 + cost[j][*b]))) else {
                    return (f32::MAX, vec![]);
                };
                let mut from = best[i].1.clone();
                from.push(i);
                (best[i].0 + cost[j][i], from)
            })
            .collect();
    }
    best[N].1.iter().map(|i| at[*i]).chain([1.0]).collect()
}

fn cell(p: V3, size: f32) -> (i32, i32, i32) {
    let [x, y, z] = p.map(|v| (v / size).floor() as i32);
    (x, y, z)
}

/// Strands a core takes at a time.
const PART: usize = 4096;

/// Run `f(number, part)` for every part on all cores: whoever is done takes the next one.
fn on_cores<T>(parts: impl ExactSizeIterator<Item = T> + Send, f: impl Fn(usize, T) + Sync) {
    let cores = std::thread::available_parallelism().map_or(1, |c| c.get()).min(parts.len());
    let line = std::sync::Mutex::new(parts.enumerate());
    let work = || loop {
        let next = line.lock().unwrap().next();
        let Some((j, part)) = next else { return };
        f(j, part);
    };
    std::thread::scope(|s| {
        (1..cores).for_each(|_| drop(s.spawn(work)));
        work();
    });
}

/// Cells of space and a strand in each. The standard hasher is most of the time tufts take.
type Cells = std::collections::HashMap<(i32, i32, i32), u32, std::hash::BuildHasherDefault<Mix>>;

#[derive(Default)]
struct Mix(u64);

impl std::hash::Hasher for Mix {
    fn write(&mut self, b: &[u8]) {
        b.iter().for_each(|&b| self.write_i32(i32::from(b)));
    }
    fn write_i32(&mut self, v: i32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(v as u32)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn finish(&self) -> u64 {
        self.0.rotate_left(26)
    }
}

/// Pull every strand towards the nearest guide strand, more so near the tip; guides lie about `size` apart.
/// `knots`: where along a strand its points stand. `combed`: hair lies to one side of a parting or to the other, so a
/// guide strand counts as further away the more it runs another way, and not at all across the parting.
#[allow(clippy::too_many_arguments)]
fn clump(g: &mut Grown, at_root: &[(V3, V3)], len: &[f32], knots: &[f32], size: f32, pull: f32, vary: f32, seed: u32, combed: bool) {
    let cell = |p: V3| cell(p, size);
    // One guide per occupied cell: the strand that comes first in a shuffled order.
    let first = |cells: &mut Cells, c: (i32, i32, i32), i: u32| {
        let e = cells.entry(c).or_insert(i);
        if rnd(i, seed) < rnd(*e, seed) {
            *e = i;
        }
    };
    let mut parts: Vec<Cells> = vec![Cells::default(); at_root.len().div_ceil(PART)];
    on_cores(parts.iter_mut().zip(at_root.chunks(PART)), |j, (cells, roots)| {
        roots.iter().enumerate().for_each(|(k, r)| first(cells, cell(r.0), (j * PART + k) as u32));
    });
    let mut guide = Cells::default();
    for (c, i) in parts.into_iter().flatten() {
        first(&mut guide, c, i);
    }
    // What the strands need of the guides, before any of them moves: from here on a cell holds the place in these lists.
    let w = g.segs + 1;
    let mut ids = Vec::with_capacity(guide.len());
    let mut old: Vec<V3> = Vec::with_capacity(guide.len() * w);
    for i in guide.values_mut() {
        let j = *i as usize;
        old.extend(&g.points[j * w..j * w + w]);
        *i = ids.len() as u32;
        ids.push(j);
    }
    // half way and at the tip, seen from the root
    let way = |c: &[V3]| [w / 2, w - 1].map(|k| unit(sub(c[k], c[0]), [0.0; 3]));
    let ways: Vec<[V3; 2]> = if combed { old.chunks_exact(w).map(way).collect() } else { vec![] };
    let last = g.segs - 1;
    on_cores(g.points.chunks_mut(PART * w).zip(g.roots.chunks_mut(PART)), |part, (points, roots)| {
        // Strands next to each other in the list mostly stand in the same cell, with the same guides around them.
        let (mut here, mut around) = (None, Vec::with_capacity(27));
        for (i, (c, r)) in (part * PART..).zip(points.chunks_exact_mut(w).zip(roots)) {
            let p = at_root[i].0;
            let (x, y, z) = cell(p);
            if here.replace((x, y, z)) != Some((x, y, z)) {
                around.clear();
                for a in -1..=1 {
                    for b in -1..=1 {
                        around.extend((-1..=1).filter_map(|c| guide.get(&(x + a, y + b, z + c)).map(|&j| j as usize)));
                    }
                }
            }
            let own = if combed { way(c) } else { [[0.0; 3]; 2] };
            let mut best = (f32::MAX, None);
            for &j in &around {
                let d = sub(at_root[ids[j]].0, p);
                let alike = if combed { smooth(0.2, 0.9, dot(own[0], ways[j][0]).min(dot(own[1], ways[j][1]))) } else { 1.0 };
                let d = dot(d, d) / (alike * alike);
                if d < best.0 {
                    best = (d, Some(j));
                }
            }
            let id = best.1.map_or(i, |j| ids[j]);
            r.shade *= 1.0 + vary * (2.0 * rnd(id as u32, seed ^ 1) - 1.0);
            let Some(j) = best.1.filter(|_| id != i) else { continue };
            let gd = &old[j * w..j * w + w];
            for (&t, q) in knots.iter().zip(c.iter_mut()).skip(1) {
                // The guide's point at the same distance from the root (past its tip: straight on).
                let x = t * len[i] / len[id].max(1e-9);
                let a = (knots.partition_point(|k| *k <= x).max(1) - 1).min(last);
                let on = add(gd[a], sub(gd[a + 1], gd[a]), (x - knots[a]) / (knots[a + 1] - knots[a]));
                *q = add(*q, sub(on, *q), pull * smooth(0.02, 0.81, t));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(s: &Strands) -> Grown {
        let p = [[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]];
        let uv = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
        grow(s, &Skin { positions: &p, normals: &[[0., 0., 1.]; 4], uvs: &uv, tris: &[[0, 1, 2], [0, 2, 3]] }, &|_| 1.0)
    }

    #[test]
    fn roots_are_even_and_stay_the_same() {
        let s = Strands { count: 4000, ..Strands::default() };
        let g = plane(&s);
        assert_eq!(g, plane(&s));
        let mut n = [0; 16];
        for i in 0..g.roots.len() {
            let p = g.points[i * (g.segs + 1)];
            n[(((p[0] + 1.0) * 2.0) as usize).min(3) + 4 * (((p[1] + 1.0) * 2.0) as usize).min(3)] += 1;
        }
        assert!(n.iter().all(|&c| (200..=300).contains(&c)), "{n:?}");
    }

    #[test]
    fn masks_guards_and_clumps() {
        let s = Strands { count: 20000, near: Some([0.0, 0.0, 0.0, 0.5]), ..Strands::default() };
        let g = plane(&s);
        assert!((1500..3500).contains(&g.roots.len()), "{}", g.roots.len());
        assert!(g.points.iter().step_by(g.segs + 1).all(|p| p[0].hypot(p[1]) <= 0.5));
        // Tufts: tips end up closer to each other than roots do.
        let tips = |clump: f32| {
            let g = plane(&Strands { count: 3000, clump, spread: 0.0, droop: 0.0, frizz: 0.0, length: 0.3, ..Strands::default() });
            let t: Vec<V3> = g.points.iter().skip(g.segs).step_by(g.segs + 1).copied().collect();
            let near = |i: usize| (0..t.len()).filter(|&j| j != i).map(|j| (t[i][0] - t[j][0]).hypot(t[i][1] - t[j][1])).fold(f32::MAX, f32::min);
            (0..200).map(near).sum::<f32>() / 200.0
        };
        assert!(tips(1.0) < 0.3 * tips(0.0), "{} {}", tips(1.0), tips(0.0));
        let g = plane(&Strands { guard: 0.1, vary: 0.0, ..Strands::default() });
        let n = g.roots.iter().filter(|r| r.shade > 1.2).count();
        assert!((1700..2300).contains(&n), "{n}");
    }

    /// The quick way through parts and cells against the plain one: every strand looks at every guide of the cells around it.
    #[test]
    fn tufts_are_the_same_to_the_bit_as_done_strand_by_strand() {
        let s = Strands { count: 3 * PART as u32, spread: 0.4, frizz: 0.2, length: 0.2, ..Strands::default() };
        let before = plane(&s);
        let at_root: Vec<(V3, V3)> = before.points.iter().step_by(before.segs + 1).map(|p| (*p, [0.0; 3])).collect();
        let len: Vec<f32> = (0..at_root.len() as u32).map(|i| 0.1 + 0.1 * rnd(i, 5)).collect();
        let (size, pull, vary, seed, w) = (0.07f32, 0.8, 0.3, 9, before.segs + 1);
        let mut quick = before.clone();
        let knots: Vec<f32> = (0..w).map(|k| k as f32 / before.segs as f32).collect();
        clump(&mut quick, &at_root, &len, &knots, size, pull, vary, seed, false);
        let cell = |i: usize| at_root[i].0.map(|v| (v / size).floor() as i32);
        let mut guides: Vec<usize> = vec![];
        for i in 0..at_root.len() {
            match guides.iter_mut().find(|j| cell(**j) == cell(i)) {
                Some(j) if rnd(i as u32, seed) < rnd(*j as u32, seed) => *j = i,
                Some(_) => {}
                None => guides.push(i),
            }
        }
        guides.sort_by_key(|j| cell(*j)); // of two that are just as near, the one in the first cell counts
        let mut plain = before.clone();
        for i in 0..at_root.len() {
            let near = |j: &&usize| (0..3).all(|a| (cell(**j)[a] - cell(i)[a]).abs() <= 1);
            let far = |j: &usize| { let d = sub(at_root[*j].0, at_root[i].0); dot(d, d) };
            let j = *guides.iter().filter(near).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap();
            plain.roots[i].shade *= 1.0 + vary * (2.0 * rnd(j as u32, seed ^ 1) - 1.0);
            for k in (1..w).filter(|_| i != j) {
                let t = k as f32 / before.segs as f32;
                let x = t * len[i] / len[j].max(1e-9);
                let a = (0..before.segs).rev().find(|a| knots[*a] <= x).unwrap();
                let gd = &before.points[j * w..j * w + w];
                let on = add(gd[a], sub(gd[a + 1], gd[a]), (x - knots[a]) / (knots[a + 1] - knots[a]));
                let q = before.points[i * w + k];
                plain.points[i * w + k] = add(q, sub(on, q), pull * smooth(0.02, 0.81, t));
            }
        }
        assert!(guides.len() > 500 && plain != before);
        assert!(quick == plain);
    }

    /// Guides to the left on the left half and to the right on the right one: a parting.
    fn parted() -> Guides {
        let mut g = Guides::default();
        for i in 0..400 {
            let (x, y) = ((i % 20) as f32 / 10.0 - 0.95, (i / 20) as f32 / 10.0 - 0.95);
            let side = if x < 0.0 { -1.0 } else { 1.0 };
            g.push(&[[x, y, 0.0], [x + 0.1 * side, y, 0.1], [x + 0.4 * side, y, -0.3 - 0.1 * y]]);
        }
        g
    }

    #[test]
    fn strands_follow_their_guides() {
        let comb = Some(Arc::new(parted()));
        let s = Strands { count: 4000, comb, segs: 8, spread: 0.0, frizz: 0.0, length_random: 0.0, ..Strands::default() };
        let g = plane(&s);
        for c in g.points.as_chunks::<9>().0 {
            let side = if c[0][0] < 0.0 { -1.0 } else { 1.0 };
            let d = sub(c[8], c[0]);
            // Near the middle line the guides of the other side are as close: they have no say.
            assert!((d[0] * side - 0.4).abs() < 1e-3 && d[1].abs() < 1e-3, "{c:?}");
            assert!((d[2] + 0.3 + 0.1 * c[0][1]).abs() < 0.012, "{c:?}");
            // as long as the guide, with short pieces over the bend
            let len = 0.02f32.sqrt() + 0.3f32.hypot(0.4 + 0.1 * c[0][1]);
            let long: Vec<f32> = c.windows(2).map(|p| { let d = sub(p[1], p[0]); dot(d, d).sqrt() }).collect();
            assert!(long.iter().sum::<f32>() > 0.985 * len, "{c:?}");
            assert!(long.iter().copied().fold(1.0, f32::min) < 0.6 * long.iter().copied().fold(0.0, f32::max), "{long:?}");
        }
        // Cut shorter they lie on the same curves; `spread` tilts them.
        let short = plane(&Strands { length_random: 1.0, ..s.clone() });
        let top = |g: &Grown| g.points.as_chunks::<9>().0.iter().map(|c| c[8][2] - c[0][2]).sum::<f32>() / 4000.0;
        assert!(top(&g) < -0.28 && top(&short) > -0.14, "{} {}", top(&g), top(&short));
        assert!(plane(&Strands { spread: 0.3, ..s.clone() }) != g);
        // Locks gather hair of one side only: with the other side's its tip would be 0.4 beyond the parting. (The middle of a
        // lock is the nearest of scattered points, so it can be farther off than the size of a lock.)
        let locks = plane(&Strands { clump: 0.9, clump_size: 0.12, ..s.clone() });
        assert!(locks != g);
        for c in locks.points.as_chunks::<9>().0 {
            assert!((c[8][0] - c[0][0]) * c[0][0].signum() > 0.1, "{c:?}");
        }
        // A stretched object stretches its guides.
        let p = [[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]];
        let big = grow_scaled(&s, &Skin { positions: &p, normals: &[], uvs: &[], tris: &[[0, 1, 2], [0, 2, 3]] }, [2.0; 3], &|_| 1.0);
        assert!(big.points.iter().zip(&g.points).all(|(a, b)| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-3)));
        // Guides far away, one alone, or none that is a curve.
        let one = |f: &dyn Fn(&mut Guides)| {
            let mut g = Guides::default();
            f(&mut g);
            plane(&Strands { comb: Some(Arc::new(g)), ..s.clone() })
        };
        let far = one(&|g| g.push(&[[50.0, 0.0, 0.0], [50.0, 0.0, 2.0]]));
        assert!(far.points.as_chunks::<9>().0.iter().all(|c| (c[8][2] - 2.0).abs() < 1e-4));
        assert_eq!(one(&|g| g.push(&[[0.0; 3]])), plane(&Strands { comb: None, ..s.clone() }));
    }

    /// Length and width are metres in the scene: a mesh of half the size at twice the scale gets the same fur.
    #[test]
    fn strands_are_as_long_on_a_scaled_object() {
        let quad = |h: f32| [[-h, -h, 0.0], [h, -h, 0.0], [h, h, 0.0], [-h, h, 0.0]];
        let tris = [[0, 1, 2], [0, 2, 3]];
        let s = Strands { count: 500, length: 0.1, width: 0.001, ..Strands::default() };
        let grown = |h: f32, k: V3| {
            grow_scaled(&s, &Skin { positions: &quad(h), normals: &[], uvs: &[], tris: &tris }, k, &|_| 1.0)
        };
        let (a, b) = (grown(1.0, [1.0; 3]), grown(0.5, [2.0; 3]));
        assert_eq!(a.roots.len(), b.roots.len());
        for (p, q) in a.points.iter().zip(&b.points) {
            assert!((0..3).all(|k| (p[k] - 2.0 * q[k]).abs() < 1e-4), "{p:?} {q:?}");
        }
        assert!((a.roots[7].width - 2.0 * b.roots[7].width).abs() < 1e-7);
        // Blades on a stretched object have the same width in the scene.
        let c = grow_scaled(&s, &Skin { positions: &quad(1.0), normals: &[], uvs: &[], tris: &tris }, [2.0, 1.0, 0.1], &|_| 1.0);
        for i in [0, 7 * (2 * c.segs + 1)] {
            let p = blades(&s, &c).0;
            let d: V3 = std::array::from_fn(|k| (p[i + 1][k] - p[i][k]) * c.scale[k]);
            assert!((dot(d, d).sqrt() - 0.001).abs() < 1e-5, "{d:?}");
        }
    }
}

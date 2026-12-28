//! `place`: copies of one or several objects over a surface, where they would really be. It knows
//! spacing, slope, height, patches, a picture from above, things to stay clear of and the camera:
//! far from it the copies get fewer and larger, decided once per copy for the whole shot, so
//! nothing pops.
use crate::displace::Eye;
use crate::eval::inverse;
use crate::geom::*;
use crate::hash::{hash2, hash3, to_01};
use kiln_ir::GeoNode;
use std::collections::HashMap;
use std::sync::Arc;

/// Keys and what they say (the `place` recipe line takes exactly these).
pub const KEYS: &[(&str, &str)] = &[
    ("on", "object to cover (default: the host)"),
    (
        "inst",
        "one object or several, with weights: Oak:3,Birch,Bush:0.5",
    ),
    ("density", "copies per m2 (default 1)"),
    ("count", "or how many in all"),
    (
        "min",
        "least distance between two copies, m (times their size)",
    ),
    ("size", "scale, a..b: many small ones, few large"),
    ("tilt", "random lean, degrees (default 3)"),
    ("align", "0 upright to 1 square to the surface (default 0)"),
    ("sink", "how deep the foot goes in, m"),
    ("slope", "steepness it grows on, a..b degrees"),
    ("height", "world z it grows on, a..b"),
    ("mask", "picture laid over it from above, white = grows"),
    (
        "patch",
        "SIZE,AMOUNT: patches of SIZE metres, AMOUNT 0 to 1",
    ),
    (
        "avoid",
        "keep clear: Road:1.5,House:1 (metres from the object, seen from above)",
    ),
    (
        "near",
        "gather at: Trunk:0.8 (metres from the object, seen from above; none farther out)",
    ),
    (
        "fade",
        "NEAR,FAR metres from the camera: fewer but larger beyond NEAR",
    ),
    ("tint", "colour variation per copy, 0 to 1"),
    (
        "tint_by",
        "chance (default) or place[,METRES]: groves of METRES (40); for trees, bushes, grass",
    ),
    ("seed", "another draw"),
];

/// Copies one `place` may make.
pub const MAX: usize = 200_000;

/// What `place` can ask the scene.
pub struct Ground<'a> {
    pub mesh: Arc<Mesh>,
    /// Ground to world, and the host's world (copies are its children).
    pub world: M4,
    pub host: M4,
    pub object: &'a crate::eval::ObjectFn<'a>,
    pub picture: &'a crate::eval::PictureFn<'a>,
    pub eyes: &'a [Eye],
}

struct Args<'a>(&'a GeoNode);

impl Args<'_> {
    fn text(&self, k: &str) -> Option<&str> {
        match self.0.arg(k)? {
            kiln_ir::GeoArg::Text(t) => Some(t),
            _ => None,
        }
    }
    fn nums(
        &self,
        k: &str,
        n: std::ops::RangeInclusive<usize>,
    ) -> Result<Option<Vec<f32>>, String> {
        let Some(a) = self.0.arg(k) else {
            return Ok(None);
        };
        let v: Option<Vec<f32>> = match a {
            kiln_ir::GeoArg::Num(v) => Some(v.iter().map(|x| *x as f32).collect()),
            kiln_ir::GeoArg::Text(t) => t
                .replace("..", ",")
                .split(',')
                .map(|x| x.trim().parse().ok())
                .collect(),
            _ => None,
        };
        match v {
            Some(v) if n.contains(&v.len()) && v.iter().all(|x| x.is_finite()) => Ok(Some(v)),
            _ => Err(format!("{k}: {}", help(k))),
        }
    }
    fn one(&self, k: &str, def: f32) -> Result<f32, String> {
        Ok(self.nums(k, 1..=1)?.map_or(def, |v| v[0]))
    }
    /// `Name:number,Name`, a bare name counts `def`.
    fn list(&self, k: &str, def: f32) -> Result<Vec<(String, f32)>, String> {
        let one = |t: &str| {
            let (n, v) = match t.trim().split_once(':') {
                Some((n, v)) => (n, v.trim().parse().ok()?),
                None => (t.trim(), def),
            };
            (!n.is_empty() && v >= 0.0).then(|| (n.to_string(), v))
        };
        let Some(t) = self.text(k) else {
            return Ok(vec![]);
        };
        let v: Option<Vec<_>> = t.split(',').map(one).collect();
        v.ok_or_else(|| format!("{k}: {}", help(k)))
    }
}

fn help(k: &str) -> &'static str {
    KEYS.iter().find(|x| x.0 == k).map_or("", |x| x.1)
}

fn rnd(i: u32, seed: u32, what: u32) -> f32 {
    to_01(hash3(i, seed, what))
}

fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a).max(1e-9)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 1 inside `a..b`, falling to 0 over `soft` outside it.
fn band(v: &[f32], soft: f32, x: f32) -> f32 {
    step(v[0] - soft, v[0], x) * (1.0 - step(v[1], v[1] + soft, x))
}

/// Smooth value noise in the plane, 0 to 1.
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (i, j) = (x.floor(), y.floor());
    let (u, v) = (step(0.0, 1.0, x - i), step(0.0, 1.0, y - j));
    let p = |a: f32, b: f32| {
        rnd(
            hash2((i + a) as i32 as u32, (j + b) as i32 as u32),
            seed,
            17,
        )
    };
    let a = p(0.0, 0.0) + (p(1.0, 0.0) - p(0.0, 0.0)) * u;
    let b = p(0.0, 1.0) + (p(1.0, 1.0) - p(0.0, 1.0)) * u;
    a + (b - a) * v
}

/// Triangles seen from above, in cells: the distance from a point to the nearest one.
struct Plan {
    cell: f32,
    tris: Vec<[[f32; 2]; 3]>,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl Plan {
    fn new(m: &Mesh, w: &M4, reach: f32) -> Plan {
        let p: Vec<V3> = m.pos.iter().map(|p| xform(w, *p)).collect();
        let tris: Vec<[[f32; 2]; 3]> = m
            .corner_tris()
            .iter()
            .map(|t| {
                t.map(|c| p[m.corner_verts[c as usize] as usize])
                    .map(|p| [p[0], p[1]])
            })
            .collect();
        let mut o = Plan {
            cell: reach.max(0.25),
            tris: vec![],
            cells: HashMap::new(),
        };
        for t in tris {
            let k = |f: fn(f32, f32) -> f32, a: usize| f(f(t[0][a], t[1][a]), t[2][a]);
            let c = |x: f32| (x / o.cell).floor() as i32;
            let (x0, x1) = (c(k(f32::min, 0) - reach), c(k(f32::max, 0) + reach));
            let (y0, y1) = (c(k(f32::min, 1) - reach), c(k(f32::max, 1) + reach));
            // a huge triangle is cheaper as a few big cells
            if i64::from(x1 - x0 + 1) * i64::from(y1 - y0 + 1) > 250_000 {
                let big = Plan {
                    cell: o.cell * 8.0,
                    ..Plan::empty()
                };
                return big.fill(m, w, reach);
            }
            for x in x0..=x1 {
                for y in y0..=y1 {
                    o.cells.entry((x, y)).or_default().push(o.tris.len() as u32);
                }
            }
            o.tris.push(t);
        }
        o
    }
    fn empty() -> Plan {
        Plan {
            cell: 1.0,
            tris: vec![],
            cells: HashMap::new(),
        }
    }
    fn fill(self, m: &Mesh, w: &M4, reach: f32) -> Plan {
        Plan::new(m, w, reach.max(self.cell))
    }
    /// Within `r` of the shape?
    fn near(&self, x: f32, y: f32, r: f32) -> bool {
        self.far(x, y, r) <= r
    }
    /// Distance to the shape, if no more than `r`; infinite beyond.
    fn far(&self, x: f32, y: f32, r: f32) -> f32 {
        let k = (
            (x / self.cell).floor() as i32,
            (y / self.cell).floor() as i32,
        );
        let one = |i: &u32| {
            let t = &self.tris[*i as usize];
            let mut side = [false; 2];
            let mut d2 = f32::MAX;
            for e in 0..3 {
                let (a, b) = (t[e], t[(e + 1) % 3]);
                let d = [b[0] - a[0], b[1] - a[1]];
                let q = [x - a[0], y - a[1]];
                let u = ((q[0] * d[0] + q[1] * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-20))
                    .clamp(0.0, 1.0);
                let (s, z) = (q[0] - d[0] * u, q[1] - d[1] * u);
                d2 = d2.min(s * s + z * z);
                side[usize::from(d[0] * q[1] - d[1] * q[0] > 0.0)] = true;
            }
            if side[0] && side[1] {
                d2.sqrt()
            } else {
                0.0
            }
        };
        let d = self
            .cells
            .get(&k)
            .into_iter()
            .flatten()
            .map(one)
            .fold(f32::MAX, f32::min);
        if d <= r {
            d
        } else {
            f32::INFINITY
        }
    }
}

/// A `place` node's settings, checked.
pub struct Setup {
    kinds: Vec<(String, f32)>,
    avoid: Vec<(String, f32)>,
    near: Vec<(String, f32)>,
    density: f32,
    count: Option<usize>,
    min: f32,
    size: [f32; 2],
    tilt: f32,
    align: f32,
    sink: f32,
    slope: Option<Vec<f32>>,
    height: Option<Vec<f32>>,
    mask: Option<String>,
    patch: Option<Vec<f32>>,
    fade: Option<Vec<f32>>,
    tint: f32,
    /// Width of the groves of `tint_by=place`, metres.
    groves: Option<f32>,
    seed: u32,
}

/// Object names a `place` node uses.
pub fn names(n: &GeoNode) -> Vec<String> {
    let a = Args(n);
    let list = |k| a.list(k, 1.0).unwrap_or_default().into_iter().map(|x| x.0);
    let mut o: Vec<String> = a.text("on").map(String::from).into_iter().collect();
    o.extend(list("inst"));
    o.extend(list("avoid"));
    o.extend(list("near"));
    o
}

impl Setup {
    /// Read and check the arguments.
    pub fn new(n: &GeoNode) -> Result<Setup, String> {
        let a = Args(n);
        for (k, _) in &n.args {
            if !KEYS.iter().any(|x| x.0 == k) {
                let all: Vec<_> = KEYS.iter().map(|x| x.0).collect();
                return Err(format!("place takes {}", all.join(" ")));
            }
        }
        let kinds = a.list("inst", 1.0)?;
        if kinds.is_empty() {
            return Err(format!("inst= is needed: {}", help("inst")));
        }
        let size = a.nums("size", 1..=2)?.unwrap_or(vec![1.0]);
        if size.iter().any(|s| *s <= 0.0) {
            return Err("size: above 0".into());
        }
        let bad = || format!("tint_by: {}", help("tint_by"));
        let groves = match n.arg("tint_by") {
            None => None,
            Some(kiln_ir::GeoArg::Text(t)) => match t.split_once(',').unwrap_or((t, "40")) {
                ("chance", "40") => None,
                ("place", w) => Some(w.trim().parse().ok().filter(|w: &f32| *w > 0.0).ok_or_else(bad)?),
                _ => return Err(bad()),
            },
            _ => return Err(bad()),
        };
        Ok(Setup {
            kinds,
            avoid: a.list("avoid", 0.5)?,
            near: a.list("near", 1.0)?,
            density: a.one("density", 1.0)?.max(0.0),
            count: a.nums("count", 1..=1)?.map(|v| v[0].max(0.0) as usize),
            min: a.one("min", 0.0)?.max(0.0),
            size: [size[0], size[size.len() - 1]],
            tilt: a.one("tilt", 3.0)?.to_radians(),
            align: a.one("align", 0.0)?.clamp(0.0, 1.0),
            sink: a.one("sink", 0.0)?,
            slope: a.nums("slope", 2..=2)?,
            height: a.nums("height", 2..=2)?,
            mask: a.text("mask").map(String::from),
            patch: a.nums("patch", 1..=2)?,
            fade: a.nums("fade", 2..=2)?,
            tint: a.one("tint", if groves.is_some() { 0.4 } else { 0.0 })?.clamp(0.0, 1.0),
            groves,
            seed: a.one("seed", 0.0)? as i32 as u32,
        })
    }
}

/// Colour steps of `tint=`: each is one more copy of the material.
pub const TINTS: usize = 6;
/// How much lighter and warmer than the material each step is.
pub(crate) const TONES: [[f32; 2]; TINTS] = [
    [-0.55, -0.3],
    [-0.3, 0.6],
    [-0.1, -0.7],
    [0.1, 0.35],
    [0.35, -0.15],
    [0.6, 0.8],
];

/// The step of a copy at `q` in groves `wide` metres across: two slow noises say how light and how warm it is here, `own`
/// (0 to 1) adds the copy's small part. Another `place` line has the same groves: oaks and birches turn together.
fn grove(q: V3, wide: f32, own: [f32; 2]) -> usize {
    let at = |k: usize| {
        let (x, y, s) = (q[0] / wide, q[1] / wide, [0x6c1f, 0x31d7][k]);
        let n = noise(x, y, s) * 0.75 + noise(x * 2.3, y * 2.3, s ^ 5) * 0.25;
        (n - 0.5) * 2.0 + (own[k] - 0.5) * 0.4
    };
    let want = [at(0), at(1)];
    let far = |t: &[f32; 2]| (t[0] - want[0]).powi(2) + (t[1] - want[1]).powi(2);
    (0..TINTS).min_by(|a, b| far(&TONES[*a]).total_cmp(&far(&TONES[*b]))).unwrap_or(0)
}

/// The copies: instances of objects in the host's space. With `tint`, the attribute `tint` holds
/// (step, amount) per copy.
pub fn place(n: &GeoNode, g: &Ground) -> Result<Instances, String> {
    let set = Setup::new(n)?;
    let Setup {
        kinds,
        seed,
        size,
        min,
        tilt,
        align,
        sink,
        slope,
        height,
        patch,
        fade,
        ..
    } = &set;
    let (seed, size, min, tilt, align, sink) = (*seed, *size, *min, *tilt, *align, *sink);
    for (k, _) in kinds {
        if (g.object)(k).is_none() {
            return Err(format!("inst={k}: no mesh object of that name"));
        }
    }
    let mask = set.mask.as_deref().map(|f| (g.picture)(f)).transpose()?;
    let plans = |key: &str, v: &[(String, f32)]| {
        let one = |(k, r): &(String, f32)| match (g.object)(k) {
            Some((m, w)) => Ok((Plan::new(&m, &w, *r), *r)),
            None => Err(format!("{key}={k}: no mesh or copies of that name")),
        };
        v.iter().map(one).collect::<Result<Vec<_>, String>>()
    };
    let (avoid, close) = (plans("avoid", &set.avoid)?, plans("near", &set.near)?);

    // triangles in the world, each with a share of the draws by its area
    let m = &g.mesh;
    let p: Vec<V3> = m.pos.iter().map(|p| xform(&g.world, *p)).collect();
    let tris: Vec<[V3; 3]> = m
        .corner_tris()
        .iter()
        .map(|t| t.map(|c| p[m.corner_verts[c as usize] as usize]))
        .collect();
    let mut sum = Vec::with_capacity(tris.len());
    let mut area = 0f64;
    for t in &tris {
        area += f64::from(len(cross(sub(t[1], t[0]), sub(t[2], t[0])))) * 0.5;
        sum.push(area);
    }
    if area <= 0.0 {
        return Ok(Instances::default());
    }
    let (lo, hi) = p.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(l, h), p| {
        (
            [0, 1, 2].map(|k| l[k].min(p[k])),
            [0, 1, 2].map(|k| h[k].max(p[k])),
        )
    });
    let count = set.count;
    // with a fixed number, draw until it is reached; with a density, draw that many and thin
    let want = count.unwrap_or(usize::MAX).min(MAX);
    let draws = match count {
        Some(n) => (n * 60).max(4000),
        None => (area * f64::from(set.density)).round() as usize,
    };
    if count.is_none() && draws > 20_000_000 {
        return Err(format!("{draws} copies over {area:.0} m2: lower density="));
    }
    // spacing: cells as wide as the largest reach
    let cell = (min * size[1].max(size[0]) * 2.0).max(1e-3);
    let mut widest = 0f32;
    let mut taken: HashMap<(i32, i32), Vec<(V3, f32)>> = HashMap::new();
    let total: f32 = kinds.iter().map(|k| k.1).sum::<f32>().max(1e-9);
    let back = inverse(&g.host);
    let mut o = Instances {
        refs: kinds.iter().map(|k| InstRef::Object(k.0.clone())).collect(),
        ..Default::default()
    };
    let mut tints = vec![];
    for i in 0..draws as u32 {
        if o.xf.len() >= want {
            break;
        }
        let r = |w: u32| rnd(i, seed, w);
        // two numbers for the triangle: one float has too few steps for a large mesh
        let u = (f64::from(r(1)) + f64::from(r(2)) / 16_777_216.0) * area;
        let t = &tris[sum.partition_point(|s| *s < u).min(tris.len() - 1)];
        let (mut b, mut c) = (r(3), r(4));
        if b + c > 1.0 {
            (b, c) = (1.0 - b, 1.0 - c);
        }
        let q: V3 = [0, 1, 2].map(|k| t[0][k] + (t[1][k] - t[0][k]) * b + (t[2][k] - t[0][k]) * c);
        let mut up = norm(cross(sub(t[1], t[0]), sub(t[2], t[0])));
        if up[2] < 0.0 {
            up = mul(up, -1.0);
        }
        // how likely a copy is here
        let mut k = 1.0;
        if let Some(s) = slope {
            k *= band(s, 4.0, up[2].clamp(-1.0, 1.0).acos().to_degrees());
        }
        if let Some(h) = height {
            k *= band(h, (h[1] - h[0]).abs() * 0.1, q[2]);
        }
        if let Some(m) = &mask {
            let at = |k: usize| (q[k] - lo[k]) / (hi[k] - lo[k]).max(1e-9);
            // half a pixel in: the picture does not repeat here
            let e = [0.5 / m.w as f32, 0.5 / m.h as f32];
            k *= m.at([at(0).clamp(e[0], 1.0 - e[0]), at(1).clamp(e[1], 1.0 - e[1])]);
        }
        if let Some(v) = patch {
            let f = 1.0 / v[0].max(1e-3);
            let s = seed ^ 0x5bd1;
            let n = noise(q[0] * f, q[1] * f, s) * 0.7
                + noise(q[0] * f * 2.7, q[1] * f * 2.7, s ^ 9) * 0.3;
            let amount = v.get(1).copied().unwrap_or(1.0).clamp(0.0, 1.0);
            k *= 1.0 - amount + amount * step(0.42, 0.58, n);
        }
        if k > 0.0 && !close.is_empty() {
            let d = close
                .iter()
                .map(|(p, r)| p.far(q[0], q[1], *r) / r.max(1e-6));
            k *= 1.0 - step(0.0, 1.0, d.fold(f32::MAX, f32::min));
        }
        if k <= 0.0 || r(5) >= k {
            continue;
        }
        // many small ones, few large: the square of an even draw
        let s = r(6);
        let mut s = size[0] + (size[1] - size[0]) * s * s;
        // far away, one copy stands for several: the same cover from fewer
        if let (Some(f), false) = (fade, g.eyes.is_empty()) {
            let d = g
                .eyes
                .iter()
                .map(|e| len(sub(e.pos, q)))
                .fold(f32::MAX, f32::min);
            let keep = (f[0].max(0.01) / d.max(0.01)).min(1.0).powf(1.2);
            let gone = 1.0 - step(f[1] * 0.85, f[1], d);
            if r(7) >= keep * gone {
                continue;
            }
            s *= (1.0 / keep.sqrt()).min(3.0);
        }
        if avoid
            .iter()
            .any(|(p, r)| p.near(q[0], q[1], r + min * s * 0.5))
        {
            continue;
        }
        if min > 0.0 {
            let c = |x: f32| (x / cell).floor() as i32;
            let (cx, cy) = (c(q[0]), c(q[1]));
            let reach = (min * (s + widest) * 0.5 / cell).ceil() as i32;
            let hit = (cx - reach..=cx + reach).any(|x| {
                (cy - reach..=cy + reach).any(|y| {
                    taken.get(&(x, y)).into_iter().flatten().any(|(p, z)| {
                        let d = sub(*p, q);
                        let l = min * (s + z) * 0.5;
                        dot(d, d) < l * l
                    })
                })
            });
            if hit {
                continue;
            }
            taken.entry((cx, cy)).or_default().push((q, s));
            widest = widest.max(s);
        }
        // which kind
        let mut w = r(8) * total;
        let kind = kinds.iter().position(|k| {
            w -= k.1;
            w < 0.0
        });
        // up: between straight and square to the surface, then a small lean
        let lean = tilt * r(9).sqrt();
        let dir = std::f32::consts::TAU * r(10);
        let z = norm(add([0.0, 0.0, 1.0 - align], mul(up, align)));
        let z = norm(add(z, mul([dir.cos(), dir.sin(), 0.0], lean.tan())));
        let yaw = std::f32::consts::TAU * r(11);
        let x = [yaw.cos(), yaw.sin(), 0.0];
        let y = norm(cross(z, x));
        let x = cross(y, z);
        let foot = sub(q, mul(z, sink * s));
        let col = |v: V3, l: f32| [v[0], v[1], v[2], l];
        let world = [
            col(mul(x, s), 0.0),
            col(mul(y, s), 0.0),
            col(mul(z, s), 0.0),
            col(foot, 1.0),
        ];
        o.xf.push(mmul(&back, &world));
        o.refi.push(kind.unwrap_or(kinds.len() - 1) as u32);
        let step = match set.groves {
            Some(w) => grove(q, w, [r(13), r(14)]) as f32,
            None => (r(12) * TINTS as f32).floor(),
        };
        tints.push([step, set.tint, 0.0]);
        if o.xf.len() > MAX {
            return Err(format!("over {MAX} copies: lower density= or set fade="));
        }
    }
    if set.tint > 0.0 {
        o.attrs.insert("tint".into(), Col::V(tints));
    }
    Ok(o)
}

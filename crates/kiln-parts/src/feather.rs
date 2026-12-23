//! Feathers: single ones (`feather`) and an open wing (`wing_fan`), as real geometry.
//!
//! A feather lies along +X from its quill (the origin), its leading edge is +Y and its upper side
//! +Z. A vane is a row of barbs: strips that leave the shaft sideways, bend towards the tip and end
//! on a leaf-shaped outline. Neighbours overlap like roof tiles, so light and shadow run along
//! them, and here and there the vane is split. `detail` sets how many strips there are: single
//! barbs close up, bundles at arm's length, one smooth leaf far away; all three have the same
//! outline and colours, so a scene can swap them by distance.
//!
//! UVs: u from quill (0) to tip (1), v across, 0.5 at the shaft and 1 at the leading edge.
use crate::build::B;
use crate::params::{choice, deg, int, len, num, ParamSpec, Params};
use crate::Slot;
use sculta_core::math::Vec3;
use sculta_core::mesh::{Face, PolyMesh};

pub(crate) type P3 = [f64; 3];

pub(crate) const SLOTS: &[Slot] = &[
    Slot::new("vane", [1.0, 1.0, 1.0], 0.62).vcol(),
    Slot::new("shaft", [1.0, 1.0, 1.0], 0.38).vcol(),
];
const KIND: ParamSpec = choice(
    "kind",
    "flight",
    &["flight", "covert", "down"],
    "long and one-sided, short and round, or fluffy",
);
const LOOK: ParamSpec = choice(
    "look",
    "falcon",
    &["falcon", "slate", "cream", "white", "black", "brown"],
    "colours and bars",
);
const DETAIL: ParamSpec = choice(
    "detail",
    "near",
    &["near", "mid", "far"],
    "single barbs, bundles, or a smooth leaf",
);
const SEED: ParamSpec = int("seed", 1, 0, 9999, "variant");
const SHADE: ParamSpec = num(
    "shade",
    0.5,
    0.0,
    1.0,
    "baked shadow where other feathers cover it",
);
pub(crate) const P_FEATHER: &[ParamSpec] = &[
    KIND,
    len("l", 0.22, 0.01, 2.0, "length, quill to tip"),
    len("w", 0.045, 0.002, 1.0, "widest part of the vane"),
    LOOK,
    DETAIL,
    SEED,
    num("curl", 0.5, -2.0, 2.0, "how far it bends down"),
    num("split", 0.4, 0.0, 1.0, "gaps in the vane"),
    SHADE,
];
pub(crate) const P_FAN: &[ParamSpec] = &[
    int("n", 10, 3, 24, "long feathers"),
    len("l", 0.28, 0.02, 3.0, "longest feather"),
    len("w", 0.062, 0.004, 1.0, "its width"),
    deg("spread", 105.0, 10.0, 180.0, "angle of the open fan"),
    int("rows", 3, 0, 5, "rows of shorter feathers over the quills"),
    LOOK,
    DETAIL,
    SEED,
    num("ragged", 0.5, 0.0, 1.0, "uneven angles, lengths and lift"),
    SHADE,
];

/// Small deterministic random numbers.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Rng {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5851_f42d_4c95_7f2d);
        r.u();
        r
    }
    /// 0..1
    pub(crate) fn u(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ z >> 31) >> 11) as f64 / (1u64 << 53) as f64
    }
    /// -1..1, mostly small
    pub(crate) fn n(&mut self) -> f64 {
        self.u() + self.u() + self.u() - 1.5
    }
}

pub(crate) fn ss(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
pub(crate) fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}
pub(crate) fn mix3(a: P3, b: P3, t: f64) -> P3 {
    [0, 1, 2].map(|k| mix(a[k], b[k], t))
}

/// Linear colours of a look: vane, bars, rim, shaft; how many bars.
struct Look {
    vane: P3,
    bar: P3,
    rim: P3,
    shaft: P3,
    bars: f64,
}

fn look(name: &str) -> Look {
    let l = |vane, bar, rim, shaft, bars| Look {
        vane,
        bar,
        rim,
        shaft,
        bars,
    };
    match name {
        "slate" => l(
            [0.17, 0.195, 0.235],
            [0.05, 0.057, 0.07],
            [0.42, 0.45, 0.49],
            [0.05, 0.045, 0.04],
            7.0,
        ),
        "cream" => l(
            [0.66, 0.55, 0.40],
            [0.12, 0.075, 0.045],
            [0.76, 0.68, 0.54],
            [0.30, 0.20, 0.11],
            4.0,
        ),
        "white" => l(
            [0.74, 0.73, 0.70],
            [0.74, 0.73, 0.70],
            [0.82, 0.82, 0.80],
            [0.55, 0.48, 0.36],
            0.0,
        ),
        "black" => l(
            [0.016, 0.017, 0.021],
            [0.016, 0.017, 0.021],
            [0.035, 0.037, 0.045],
            [0.02, 0.018, 0.017],
            0.0,
        ),
        "brown" => l(
            [0.23, 0.135, 0.07],
            [0.07, 0.04, 0.022],
            [0.52, 0.37, 0.22],
            [0.09, 0.055, 0.03],
            5.0,
        ),
        _ => l(
            [0.115, 0.088, 0.068],
            [0.46, 0.34, 0.215],
            [0.56, 0.46, 0.34],
            [0.16, 0.10, 0.06],
            8.0,
        ),
    }
}

struct Feather<'a> {
    kind: &'a str,
    look: &'a str,
    detail: &'a str,
    l: f64,
    w: f64,
    curl: f64,
    split: f64,
    shade: f64,
    /// More shadow along the trailing side, where the next feather of a fan lies on it.
    under: f64,
    seed: u64,
}

/// Where a feather goes: a frame (columns x, y, z) and an origin.
struct At {
    m: [P3; 3],
    o: P3,
}

impl At {
    const HERE: At = At {
        m: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        o: [0.0; 3],
    };
    /// Along `yaw` in the XY plane, rolled about its shaft and pitched up (radians).
    fn turned(yaw: f64, roll: f64, pitch: f64, o: P3) -> At {
        let (sy, cy) = yaw.sin_cos();
        let (sr, cr) = roll.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        let turn = |p: P3| {
            // roll about x, then pitch about y, then yaw about z
            let p = [p[0], p[1] * cr - p[2] * sr, p[1] * sr + p[2] * cr];
            let p = [p[0] * cp - p[2] * sp, p[1], p[0] * sp + p[2] * cp];
            [p[0] * cy - p[1] * sy, p[0] * sy + p[1] * cy, p[2]]
        };
        At {
            m: [
                turn([1.0, 0.0, 0.0]),
                turn([0.0, 1.0, 0.0]),
                turn([0.0, 0.0, 1.0]),
            ],
            o,
        }
    }
    fn put(&self, p: P3) -> Vec3 {
        let q: P3 = std::array::from_fn(|k| {
            self.o[k] + self.m[0][k] * p[0] + self.m[1][k] * p[1] + self.m[2][k] * p[2]
        });
        Vec3::new(q[0], q[1], q[2])
    }
}

/// A corner: vertex, UV and colour.
pub(crate) type Corner = (usize, [f64; 2], P3);

pub(crate) fn face(m: &mut PolyMesh, c: &[Corner], slot: u16) {
    let id = m.faces.len() as _;
    let mut f = Face::new(c.iter().map(|x| x.0).collect::<Vec<_>>(), id, 0);
    f.mat_id = slot;
    f.uvs = c.iter().map(|x| [x.1[0] as f32, x.1[1] as f32]).collect();
    f.colors = c
        .iter()
        .map(|x| [x.2[0] as f32, x.2[1] as f32, x.2[2] as f32, 1.0])
        .collect();
    m.faces.push(f);
}

impl Feather<'_> {
    /// What makes this seed its own feather, each about -1 to 1: width, balance of the two sides,
    /// bend, where the bars start, how many there are.
    fn own(&self) -> [f64; 5] {
        let mut g = Rng::new(self.seed ^ 0x00fe_a7e5);
        std::array::from_fn(|_| g.u() * 2.0 - 1.0)
    }
    /// Where the vane starts, as a part of the length.
    fn quill(&self) -> f64 {
        match self.kind {
            "flight" => 0.13,
            "covert" => 0.07,
            _ => 0.05,
        }
    }
    /// Half width of the vane at `t` (0 at the end of the quill, 1 at the tip).
    fn half(&self, t: f64, side: f64) -> f64 {
        let (lead, rise, from, blunt) = match self.kind {
            // the leading side is narrow and gives way before the tip
            "flight" if side > 0.0 => (0.30, 0.16, 0.52, 0.62),
            "flight" => (0.70, 0.24, 0.66, 0.50),
            "covert" => (if side > 0.0 { 0.46 } else { 0.54 }, 0.42, 0.46, 0.56),
            _ => (0.5, 0.35, 0.40, 0.45),
        };
        let [wide, lean, ..] = self.own();
        let lead = lead * (1.0 + 0.08 * wide + 0.10 * lean * side);
        let r = 1.0 - (1.0 - (t / rise).min(1.0)).powi(2);
        let k = ((t - from) / (1.0 - from)).clamp(0.0, 1.0);
        self.w * lead * r.powf(0.75) * (1.0 - k * k).max(0.0).powf(blunt)
    }
    /// A point of the feather: `x` along (0 to 1), `y` across in metres, `z` above the surface.
    fn bend(&self, x: f64, y: f64, z: f64) -> P3 {
        let c = y / self.w;
        let back = if self.kind == "flight" { 0.05 } else { 0.0 } + 0.035 * self.own()[2];
        [
            self.l * x,
            y - back * self.l * x * x,
            z - self.curl * (0.16 * self.l * x * x + 0.55 * self.w * c * c),
        ]
    }
    /// Colour at `t` along the vane and `v` across (-1 trailing edge, 1 leading edge).
    fn color(&self, k: &Look, t: f64, v: f64, r: f64) -> P3 {
        let mut c = k.vane;
        if k.bars > 0.0 {
            // bars slant with the barbs, are strongest on the inner web and stop before the tip
            let [.., first, many] = self.own();
            let p = (t - 0.10 * v.abs()) * (k.bars + many) + 0.5 * first + 0.12 * (r * 9.0).sin();
            let d = (p - p.floor() - 0.5).abs() * 2.0;
            let side = if v < 0.0 { 1.0 } else { 0.55 };
            let on = ss(0.50, 0.74, d) * side * ss(0.03, 0.12, v.abs()) * (1.0 - ss(0.84, 0.93, t));
            c = mix3(c, k.bar, on * 0.9);
        }
        let rim = ss(0.86, 1.0, v.abs()).max(ss(0.955, 1.0, t));
        c = mix3(c, k.rim, rim * 0.75);
        // paler and downy at the base
        c = mix3(c, k.rim, (1.0 - ss(0.0, 0.16, t)) * 0.35);
        let dark = 1.0 - self.shade * 0.82 * (1.0 - ss(0.02, 0.42, t));
        let web = 1.0 - self.shade * self.under * 0.75 * ss(0.10, 0.75, -v);
        // a groove beside the shaft
        let groove = 1.0 - 0.35 * (1.0 - ss(0.0, 0.10, v.abs()));
        let s = dark * web * groove * (1.0 + 0.30 * r);
        c.map(|x| (x * s).clamp(0.0, 1.0))
    }

    fn add(&self, m: &mut PolyMesh, at: &At) {
        let k = look(self.look);
        let mut g = Rng::new(self.seed);
        let q = self.quill();
        let down = self.kind == "down";
        // strips per side, points along a strip, points around the shaft, along it
        let (n, seg, round, along) = match self.detail {
            "near" => (80, 6, 6, 16),
            "mid" => (24, 4, 4, 8),
            _ => (16, 3, 3, 5),
        };
        let whole = self.detail == "far";
        // the end of the shaft, where the last barbs leave it
        const END: f64 = 0.90;
        for side in [1.0, -1.0] {
            // splits: the barbs on both sides of one lean apart
            let mut splits = vec![];
            for _ in 0..(self.split * 5.0 * (0.4 + g.u())).round() as usize {
                let gap = (0.02 + 0.035 * g.u()) * (0.5 + self.split);
                splits.push((0.18 + 0.74 * g.u(), gap, 0.25 + 0.4 * g.u()));
            }
            // a barb: `r` which one (0 to 1 along the vane), `u` along it
            let path = |r: f64, u: f64, wild: f64| -> ([f64; 2], f64, f64) {
                let fwd = if down { 0.20 } else { 0.11 };
                let root = r * END;
                let mut tip = fwd + (1.0 - fwd) * r;
                for (s, gap, from) in &splits {
                    let d = r - s;
                    let near = (-(d / 0.05).powi(2)).exp();
                    tip += d.signum() * gap * near * ss(*from, 1.0, u);
                }
                tip = tip.clamp(0.0, 1.0);
                let long = 1.0 + wild;
                let y1 = self.half(tip, side) * long;
                // leaves the shaft sideways, then bends to the tip
                let (cx, cy) = (mix(root, tip, 0.34), y1 * 0.62);
                let a = 1.0 - u;
                let x = a * a * root + 2.0 * a * u * cx + u * u * tip;
                let y = 2.0 * a * u * cy + u * u * y1;
                ([x, y * side], tip, u)
            };
            let point = |r: f64, u: f64, wild: f64, lift: f64| {
                let ([x, y], _, _) = path(r, u, wild);
                let p = self.bend(q + (1.0 - q) * x, y, lift);
                let half = self.half(x.clamp(0.0, 1.0), side).max(self.w * 0.02);
                let v = (y / half).clamp(-1.0, 1.0) * mix(0.35, 1.0, u).max(u);
                (p, x, v)
            };
            let uv = |x: f64, y: f64| [q + (1.0 - q) * x, 0.5 + 0.5 * y];
            if whole {
                let mut id = vec![];
                for i in 0..=n {
                    // closer together towards the tip, where the outline turns
                    let r = 1.0 - (1.0 - i as f64 / n as f64).powf(1.4);
                    for j in 0..=seg {
                        let (p, x, v) = point(r, j as f64 / seg as f64, 0.0, 0.0);
                        m.verts.push(at.put(p));
                        id.push((m.verts.len() - 1, uv(x, v), self.color(&k, x, v, 0.0)));
                    }
                }
                for i in 0..n {
                    for j in 0..seg {
                        let a = i * (seg + 1) + j;
                        let mut c = [id[a], id[a + seg + 1], id[a + seg + 2], id[a + 1]];
                        if side < 0.0 {
                            c.reverse();
                        }
                        face(m, &c, 0);
                    }
                }
                continue;
            }
            let step = 1.0 / n as f64;
            for i in 0..n {
                let r = (i as f64 + 0.5) * step;
                let tone = g.n() * if self.detail == "near" { 0.8 } else { 0.45 };
                // the first barbs are loose down
                let loose = if down { 1.0 } else { 1.0 - ss(0.01, 0.08, r) };
                let wild = g.n() * mix(0.008, 0.25, loose);
                let jr = if self.detail == "near" { 1.0 } else { 0.3 }
                    * g.n()
                    * step
                    * mix(0.22, 2.0, loose)
                    * (1.0 - 0.8 * ss(0.8, 1.0, r));
                let tilt = self.w
                    * (0.012 + 0.008 * g.u())
                    * if self.detail == "near" { 1.0 } else { 1.3 };
                let wave = g.n() * self.w * mix(0.006, 0.16, loose);
                let thin = mix(1.0, 0.45, loose);
                let mut last: Option<[Corner; 2]> = None;
                for j in 0..=seg {
                    let u = j as f64 / seg as f64;
                    // overlaps its neighbours at the shaft, ends in a point of its own
                    let taper = if self.detail == "near" { 0.80 } else { 0.95 };
                    let half =
                        step * thin * mix(0.85, taper, u * u) * if j == seg { 0.55 } else { 1.0 };
                    let lift = wave * u * u;
                    let e = [-1.0, 1.0].map(|s: f64| {
                        let r = (r + jr * u + s * half).clamp(0.0, 1.0);
                        // the edge towards the tip dives under the next strip
                        let (p, x, v) = point(r, u, wild, lift - s * tilt * (1.0 - 0.4 * u));
                        m.verts.push(at.put(p));
                        let shade = tone - 0.35 * s;
                        (
                            m.verts.len() - 1,
                            uv(x, v),
                            self.color(&k, x, v, shade * 0.6),
                        )
                    });
                    if let Some(b) = last {
                        let mut c = [b[0], b[1], e[1], e[0]];
                        if side < 0.0 {
                            c.reverse();
                        }
                        face(m, &c, 0);
                    }
                    last = Some(e);
                }
            }
        }
        // shaft: round and pale at the quill, thin and darker at the tip
        let r0 = (self.w * 0.034).min(self.l * 0.012) * if down { 0.6 } else { 1.0 };
        let mut ring: Vec<Corner> = vec![];
        for i in 0..=along {
            let t = i as f64 / along as f64;
            let x = t * mix(q, 1.0, END + 0.05);
            let r = r0 * mix(1.0, 0.10, t.powf(1.25)) * ss(-0.05, 0.02, t);
            let c = mix3(mix3(k.rim, k.shaft, 0.35), k.shaft, ss(0.05, 0.5, t));
            let s = 1.0 - self.shade * 0.6 * (1.0 - ss(q, q + 0.35, x));
            let mut now = vec![];
            for j in 0..round {
                let a = std::f64::consts::TAU * j as f64 / round as f64;
                let p = self.bend(x, 0.0, r * 0.35 + r * a.sin() * 0.8);
                m.verts.push(at.put([p[0], p[1] + r * a.cos(), p[2]]));
                let v = j as f64 / round as f64;
                now.push((m.verts.len() - 1, [x, v], c.map(|x| x * s)));
            }
            if i > 0 {
                for j in 0..round {
                    let n = (j + 1) % round;
                    face(m, &[ring[j], ring[n], now[n], now[j]], 1);
                }
            }
            ring = now;
        }
    }
}

pub(crate) fn feather(p: &Params, b: &mut B) -> Result<(), String> {
    let mut m = PolyMesh::new();
    Feather {
        kind: p.s("kind"),
        look: p.s("look"),
        detail: p.s("detail"),
        l: p.f("l"),
        w: p.f("w"),
        curl: p.f("curl"),
        split: p.f("split"),
        shade: p.f("shade"),
        under: 0.0,
        seed: p.i("seed") as u64,
    }
    .add(&mut m, &At::HERE);
    b.sheet(m);
    Ok(())
}

/// An open wing's hand, seen from above: long feathers fan out from the wrist (the origin), the
/// middle one along +X, the leading edge towards +Y; rows of shorter ones cover the quills.
pub(crate) fn fan(p: &Params, b: &mut B) -> Result<(), String> {
    let mut m = PolyMesh::new();
    let (n, l, w) = (p.i("n") as usize, p.f("l"), p.f("w"));
    let (spread, rag) = (p.f("spread").to_radians(), p.f("ragged"));
    let rows = p.i("rows") as usize;
    let mut g = Rng::new(p.i("seed") as u64 + 77);
    for row in 0..=rows {
        // each row is shorter, denser and higher than the one before
        let k = row as f64 / (rows.max(1)) as f64;
        let size = if row == 0 { 1.0 } else { mix(0.58, 0.20, k) };
        let count = if row == 0 { n } else { n + 2 + 3 * row };
        for i in 0..count {
            let t = i as f64 / (count - 1).max(1) as f64;
            // from the inner feather (trailing) to the outer one (leading)
            let yaw = (t - 0.5) * spread * (1.0 + 0.04 * row as f64) + rag * 0.07 * g.n();
            let tip = 0.70 + 0.30 * (std::f64::consts::PI * (0.10 + 0.72 * t)).sin();
            let long = l * size * tip * (1.0 + rag * 0.05 * g.n());
            let wide = w * mix(1.0, 0.74, t) * if row == 0 { 1.0 } else { mix(0.72, 0.50, k) };
            // the inner feather lies on the outer one; its leading edge rises over a dark gap
            let lift =
                w * (0.055 * (count - 1 - i) as f64 / count as f64 * 4.0 + 0.16 * row as f64);
            let from = l * (0.035 + 0.02 * row as f64);
            let (s, c) = yaw.sin_cos();
            Feather {
                kind: if row == 0 { "flight" } else { "covert" },
                look: p.s("look"),
                // the short rows are mostly covered
                detail: if row > 0 && p.s("detail") == "near" {
                    "mid"
                } else {
                    p.s("detail")
                },
                l: long,
                w: wide,
                curl: 0.35 + 0.25 * k + rag * 0.25 * g.n(),
                split: 0.35 * rag + 0.15,
                shade: p.f("shade"),
                under: 1.0,
                seed: (g.u() * 1e9) as u64,
            }
            .add(
                &mut m,
                &At::turned(
                    yaw,
                    0.13 + rag * 0.05 * g.n(),
                    0.02 * row as f64 + rag * 0.02 * g.n(),
                    [from * c, from * s, lift],
                ),
            );
        }
    }
    b.sheet(m);
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::make;

    fn kv(s: &str) -> Vec<(String, String)> {
        s.split_whitespace()
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| (k.into(), v.into()))
            .collect()
    }

    fn bounds(s: &str) -> (usize, [f64; 6]) {
        let m = make("feather", &kv(s)).expect(s).mesh;
        let mut b = [1e9, 1e9, 1e9, -1e9, -1e9, -1e9];
        for v in &m.verts {
            for (k, x) in [v.x, v.y, v.z].into_iter().enumerate() {
                b[k] = f64::min(b[k], x);
                b[k + 3] = f64::max(b[k + 3], x);
            }
        }
        (m.faces.len(), b)
    }

    #[test]
    fn details_share_an_outline() {
        for kind in ["flight", "covert"] {
            let at = |d| bounds(&format!("kind={kind} detail={d} split=0"));
            let (a, b, c) = (at("near"), at("mid"), at("far"));
            assert!(a.0 > 4 * b.0 && b.0 > 2 * c.0, "{} {} {}", a.0, b.0, c.0);
            for k in [0, 1, 3, 4] {
                assert!(
                    (a.1[k] - c.1[k]).abs() < 0.004,
                    "{kind} {k}: {:?} {:?}",
                    a.1,
                    c.1
                );
                assert!(
                    (b.1[k] - c.1[k]).abs() < 0.004,
                    "{kind} {k}: {:?} {:?}",
                    b.1,
                    c.1
                );
            }
            // quill at the origin, as long as asked
            assert!(
                a.1[0].abs() < 1e-9 && (a.1[3] - 0.22).abs() < 0.004,
                "{:?}",
                a.1
            );
        }
    }

    #[test]
    fn faces_look_up_and_carry_colour() {
        for part in ["feather", "wing_fan"] {
            for d in ["near", "mid", "far"] {
                let m = make(part, &kv(&format!("detail={d} curl=0"))[..1])
                    .expect("part")
                    .mesh;
                let vane: Vec<usize> = (0..m.faces.len())
                    .filter(|f| m.faces[*f].mat_id == 0)
                    .collect();
                let up = vane.iter().filter(|f| m.face_normal(**f).z > 0.0).count();
                assert!(
                    up * 100 > vane.len() * 97,
                    "{part} {d}: {up} of {}",
                    vane.len()
                );
                assert!(m
                    .faces
                    .iter()
                    .all(|f| f.colors.len() == f.verts.len() && f.uvs.len() == f.verts.len()));
                let ok = |x: &f32| x.is_finite() && (0.0..=1.0).contains(x);
                assert!(m
                    .faces
                    .iter()
                    .flat_map(|f| f.colors.iter().flatten())
                    .all(ok));
            }
        }
    }

    #[test]
    fn seeds_give_variants() {
        let v = |s: u32| {
            make("feather", &kv(&format!("seed={s}")))
                .expect("feather")
                .glb()
                .expect("glb")
        };
        assert!(v(1) != v(2) && v(2) != v(3) && v(1) == v(1));
    }
}

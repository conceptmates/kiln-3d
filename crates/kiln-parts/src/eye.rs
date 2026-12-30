//! An eye that holds up in a close-up: white, a cornea that bulges, an iris sunk behind it with
//! fibres, a dark rim, and lids with the line of water that lies on the lower one.
//!
//! It looks along -Y with +Z up; the origin is the middle of the ball. The cornea is clear and the
//! iris lies deeper than the white, so the iris shifts and shades as the eye turns, as a real one.
use crate::build::B;
use crate::feather::{face, mix, mix3, ss, Corner, Rng, P3};
use crate::params::{choice, flag, int, len, num, ParamSpec, Params};
use crate::Slot;
use sculta_core::math::Vec3;
use sculta_core::mesh::PolyMesh;
use std::f64::consts::{PI, TAU};

pub(crate) const SLOTS: &[Slot] = &[
    Slot::new("white", [1.0, 1.0, 1.0], 0.14).vcol(),
    Slot::new("iris", [1.0, 1.0, 1.0], 0.45).vcol(),
    Slot::new("cornea", [1.0, 1.0, 1.0], 0.0).glass(),
    Slot::new("lid", [1.0, 1.0, 1.0], 0.5).vcol(),
    Slot::new("wet", [1.0, 1.0, 1.0], 0.02).glass(),
];
pub(crate) const PARAMS: &[ParamSpec] = &[
    len("r", 0.012, 0.001, 2.0, "radius of the ball"),
    choice(
        "look",
        "brown",
        &["brown", "hazel", "green", "blue", "grey", "amber", "black"],
        "iris colour",
    ),
    choice(
        "pupil",
        "round",
        &["round", "slit", "bar"],
        "human or bird, cat, goat",
    ),
    num("wide", 0.35, 0.1, 0.85, "pupil, part of the iris"),
    num(
        "iris",
        0.49,
        0.25,
        0.92,
        "iris, part of the ball; birds 0.8",
    ),
    flag(
        "cornea",
        false,
        "true: a clear shell over a sunken iris; darker, and `fast` does not see the iris behind it",
    ),
    flag("lids", true, "eyelids and the wet line"),
    num("open", 1.0, 0.0, 1.6, "how far the lids are apart"),
    choice(
        "detail",
        "near",
        &["near", "mid", "far"],
        "20k, 4k or 800 triangles",
    ),
    int("seed", 1, 0, 9999, "fibres and veins"),
];

/// A sheet of nu by nv quads; `f(u, v)` gives place, UV and colour. Seen from the side where u goes
/// right and v goes up.
fn sheet(
    m: &mut PolyMesh,
    n: [usize; 2],
    slot: u16,
    round: bool,
    f: &dyn Fn(f64, f64) -> (P3, P3),
) {
    let mut rows: Vec<Vec<Corner>> = vec![];
    let nu = if round { n[0] } else { n[0] + 1 };
    for j in 0..=n[1] {
        let v = j as f64 / n[1] as f64;
        let row = (0..nu).map(|i| {
            let u = i as f64 / n[0] as f64;
            let (p, c) = f(u, v);
            // x right, y up, z towards the viewer: that is -Y
            m.verts.push(Vec3::new(p[0], -p[2], p[1]));
            (m.verts.len() - 1, [u, v], c.map(|x| x.clamp(0.0, 1.0)))
        });
        let mut row: Vec<Corner> = row.collect();
        // a row drawn into one point is one vertex
        let (first, pole) = (row[0].0, m.verts[row[0].0]);
        let far = |c: &Corner| {
            let v = m.verts[c.0];
            (v.x - pole.x).abs() + (v.y - pole.y).abs() + (v.z - pole.z).abs() > 1e-9
        };
        if !row.iter().any(far) {
            m.verts.truncate(first + 1);
            for c in &mut row {
                c.0 = first;
            }
        }
        rows.push(row);
    }
    for j in 0..n[1] {
        for i in 0..n[0] {
            let k = (i + 1) % nu;
            let end = |mut c: Corner| {
                if round && k == 0 {
                    c.1[0] = 1.0;
                }
                c
            };
            let q = [
                rows[j][i],
                end(rows[j][k]),
                end(rows[j + 1][k]),
                rows[j + 1][i],
            ];
            // around a point they are triangles
            let mut c: Vec<Corner> = vec![];
            for x in q {
                if !c.iter().any(|y| y.0 == x.0) {
                    c.push(x);
                }
            }
            if c.len() > 2 {
                face(m, &c, slot);
            }
        }
    }
}

/// Colours of an iris: outer part, inner ring, fibres. Blue, green and brown are those of people as measured (Edwards and
/// others 2016): much greyer than the word says, beside skin they look strong enough.
fn look(name: &str) -> [P3; 3] {
    match name {
        "hazel" => [[0.13, 0.12, 0.04], [0.24, 0.11, 0.03], [0.30, 0.24, 0.09]],
        "green" => [[0.115, 0.135, 0.085], [0.20, 0.16, 0.075], [0.29, 0.32, 0.21]],
        "blue" => [[0.135, 0.17, 0.205], [0.24, 0.225, 0.185], [0.37, 0.43, 0.48]],
        "grey" => [[0.17, 0.20, 0.23], [0.25, 0.24, 0.21], [0.44, 0.49, 0.53]],
        "amber" => [[0.46, 0.20, 0.02], [0.60, 0.34, 0.04], [0.80, 0.50, 0.08]],
        "black" => [
            [0.018, 0.012, 0.009],
            [0.03, 0.018, 0.012],
            [0.05, 0.032, 0.022],
        ],
        _ => [
            [0.115, 0.055, 0.029],
            [0.18, 0.092, 0.045],
            [0.28, 0.16, 0.085],
        ],
    }
}

/// Smooth noise around a circle, -1 to 1: `n` bumps in a turn.
fn ring(turn: f64, n: usize, seed: u64) -> f64 {
    let x = turn.rem_euclid(1.0) * n as f64;
    let (i, t) = (x.floor() as usize, x - x.floor());
    let at = |i: usize| Rng::new(seed.wrapping_mul(977) ^ (i % n) as u64).u() * 2.0 - 1.0;
    mix(at(i), at(i + 1), t * t * (3.0 - 2.0 * t))
}

pub(crate) fn eye(p: &Params, b: &mut B) -> Result<(), String> {
    let mut m = PolyMesh::new();
    let lod = match p.s("detail") {
        "near" => 0,
        "mid" => 1,
        _ => 2,
    };
    let seed = p.i("seed") as u64;
    let edge = p.f("iris");
    // where the iris ends on the ball
    let rim = edge.asin();
    let flat = rim.cos();
    let polar =
        |a: f64, t: f64, r: f64| [r * t.sin() * a.cos(), r * t.sin() * a.sin(), r * t.cos()];

    // the white: clean in front, warmer and veined towards the corners, dark where the iris begins
    let around = [160, 64, 28][lod];
    let white = |u: f64, v: f64| {
        let t = mix(PI, rim * 0.985, 1.0 - (1.0 - v).powf(1.25));
        let a = u * TAU;
        let mut c = mix3(
            [0.80, 0.77, 0.73],
            [0.74, 0.55, 0.48],
            ss(rim + 0.35, 1.7, t),
        );
        let far = ss(rim + 0.18, rim + 0.7, t);
        for (k, n) in [(0u64, 13usize), (1, 23)] {
            // a vein wanders outwards
            let w = u + 0.012 * (t * 9.0 + k as f64 * 2.0).sin() + 0.006 * (t * 23.0).sin();
            let x = ring(w, n, seed + 31 * k).abs();
            c = mix3(c, [0.55, 0.13, 0.10], 0.5 * far * (1.0 - ss(0.0, 0.10, x)));
        }
        let dark = 1.0 - ss(rim, rim + 0.10, t);
        (polar(a, t, 1.0), mix3(c, [0.10, 0.085, 0.08], 0.85 * dark))
    };
    sheet(&mut m, [around, [40, 18, 9][lod]], 0, true, &white);

    // the iris: a shallow bowl behind the cornea, fibres raised, a hole in the middle
    let [outer, inner, fibre] = look(p.s("look"));
    let wide = p.f("wide");
    let hole = |a: f64| {
        let (x, y) = (a.cos(), a.sin());
        let e = |rx: f64, ry: f64| 1.0 / ((x / rx).powi(2) + (y / ry).powi(2)).sqrt();
        match p.s("pupil") {
            "slit" => e(wide * 0.32, 0.80),
            "bar" => e(0.78, wide * 0.55),
            _ => wide,
        }
    };
    let sunk = 0.085 * edge / 0.49;
    // the cornea is rounder than the ball, so it stands out
    let bow = (edge * 1.35).min(0.93);
    let mid = flat + 0.006 - (bow * bow - edge * edge).sqrt();
    let dome = |r: f64| mid + (bow * bow - r * r).sqrt();
    let clear = p.b("cornea");
    let slot = if clear { 1 } else { 0 };
    let iris = |u: f64, v: f64| {
        let a = u * TAU;
        let r0 = hole(a);
        // v: 0 rim to 1 hole
        let s = 1.0 - v;
        let r = edge * mix(r0, 1.0, s);
        // hundreds of fibres, each wanders a little on its way out, and fine ones lie between the strong
        let way = |k: f64, n: usize| u + 0.0022 * (s * k + 6.0 * ring(u, n, seed)).sin();
        let (warp, thin) = (way(7.0, 9), way(9.0, 13));
        let f = 0.55 * ring(warp, 128, seed ^ 5) + 0.45 * ring(thin, 250, seed ^ 6);
        let z =
            flat - sunk + 0.035 * edge * (1.0 - s) + 0.012 * edge * f * ss(0.0, 0.2, v) * (1.0 - v);
        // a brighter ring around the pupil with a ragged edge
        let near = 1.0 - ss(0.22, 0.42 + 0.10 * ring(u, 40, seed ^ 7), s);
        let mut c = mix3(outer, inner, near);
        c = mix3(c, fibre, ss(-0.25, 0.7, f) * (0.65 + 0.25 * ring(u, 23, seed ^ 9)));
        let crypt =
            ss(0.45, 0.85, ring(warp, 17, seed ^ 8)) * ss(0.25, 0.4, s) * (1.0 - ss(0.5, 0.75, s));
        c = mix3(c, outer.map(|x| x * 0.45), crypt * 0.7);
        let k = (1.0 - 0.88 * ss(0.80, 0.99, s)) * (1.0 - 0.85 * (1.0 - ss(0.0, 0.05, s)));
        {
            let z = if clear { z } else { dome(r) };
            ([r * a.cos(), r * a.sin(), z], c.map(|x| x * k))
        }
    };
    sheet(
        &mut m,
        [[512, 72, 28][lod], [24, 7, 3][lod]],
        slot,
        true,
        &iris,
    );
    // black behind the hole, and a wall between iris and white
    let back = |u: f64, v: f64| {
        let a = u * TAU;
        let r = edge * hole(a) * 1.04 * (1.0 - v);
        (
            [
                r * a.cos(),
                r * a.sin(),
                if clear {
                    flat - sunk - 0.03
                } else {
                    dome(r) - 0.002
                },
            ],
            [0.002; 3],
        )
    };
    sheet(&mut m, [[64, 40, 28][lod], 6], slot, true, &back);
    let wall = |u: f64, v: f64| {
        let a = u * TAU;
        let z = mix(flat + 0.012, flat - sunk, v);
        ([edge * a.cos(), edge * a.sin(), z], [0.02, 0.016, 0.014])
    };
    if clear {
        sheet(&mut m, [[96, 40, 28][lod], 1], 1, true, &wall);
    }

    // it runs out on the white
    let cornea = |u: f64, v: f64| {
        let a = u * TAU;
        let s = 1.0 - v;
        let z = if s <= 0.86 {
            let r = edge * s / 0.86;
            return ([r * a.cos(), r * a.sin(), dome(r)], [1.0; 3]);
        } else {
            (s - 0.86) / 0.14
        };
        let t = rim + 0.13 * z;
        (
            polar(a, t, 1.0 + mix(0.006, -0.004, ss(0.0, 1.0, z))),
            [1.0; 3],
        )
    };
    if clear {
        sheet(
            &mut m,
            [[96, 40, 20][lod], [22, 10, 5][lod]],
            2,
            true,
            &cornea,
        );
    }

    if p.b("lids") {
        lids(&mut m, p.f("open"), edge, mid + bow, lod);
    }
    let r = p.f("r");
    for v in &mut m.verts {
        *v = Vec3::new(v.x * r, v.y * r, v.z * r);
    }
    b.sheet(m);
    Ok(())
}

/// Two lids around an almond opening, their rims as thick as real ones, water along the lower rim.
fn lids(m: &mut PolyMesh, open: f64, edge: f64, top: f64, lod: usize) {
    let grow = edge / 0.49;
    // half the width of the opening, and how far the rims go up and down
    let half = (0.86 * grow.sqrt()).min(1.25);
    let gap = |a: f64, side: f64| {
        let x = (a / half).abs().min(1.0);
        // the upper rim peaks towards the nose, the lower one away from it
        let lean = 1.0 + 0.22 * side * a / half;
        let h = if side > 0.0 { 0.52 } else { 0.34 } * open * grow.sqrt();
        side * h * (1.0 - x.powf(2.3)).max(0.0) * lean - 0.05 * a
    };
    // clear of the cornea
    let clear = |a: f64, b: f64| {
        let t = (a.cos() * b.cos()).clamp(-1.0, 1.0).acos();
        1.012 + (top - 1.0) * (-(t / (0.62 * grow)).powi(2)).exp()
    };
    let at = |a: f64, b: f64, r: f64| [r * a.sin() * b.cos(), r * b.sin(), r * a.cos() * b.cos()];
    let n = [96, 40, 18][lod];
    let rows = [22, 10, 5][lod];
    let thick = 0.075;
    for side in [1.0, -1.0] {
        let lid = |u: f64, v: f64| {
            let v = if side > 0.0 { v } else { 1.0 - v };
            let a = mix(-1.42, 1.42, u);
            let from = gap(a, side);
            // first the rim, from the ball outwards, then the skin
            let (b, r, c) = if v < 0.16 {
                let k = v / 0.16;
                let round = 0.022 * (k * PI).sin();
                (
                    from - side * round,
                    clear(a, from) + thick * k,
                    mix3([0.62, 0.27, 0.22], [0.55, 0.32, 0.25], k),
                )
            } else {
                let k = (v - 0.16) / 0.84;
                let b = mix(from, side * 1.25, k.powf(1.25));
                // the fold over the upper lid
                let line = 0.30 * open.min(1.0) + 0.06;
                let d = (b - from).abs();
                let deep = if side > 0.0 { 0.045 } else { 0.018 } * (1.0 - ss(0.55, 1.2, a.abs()));
                let fold = deep * (-((d - line) / 0.055).powi(2)).exp();
                let c = mix3([0.55, 0.32, 0.25], [0.62, 0.41, 0.33], ss(0.0, 0.2, d));
                let c = mix3(c, [0.40, 0.22, 0.17], fold * 12.0);
                (b, clear(a, b) + thick + 0.05 * ss(0.0, 0.8, d) - fold, c)
            };
            (at(a, b, r), c)
        };
        sheet(m, [n, rows], 3, false, &lid);
    }
    let wet = |u: f64, v: f64| {
        let a = mix(-half, half, u) * 0.985;
        let q = v * TAU;
        let size = 0.020 * (1.0 - (a / half).abs().powi(6)).max(0.02);
        let b = gap(a, -1.0) + 0.006 + size * q.sin();
        (at(a, b, clear(a, b) - 0.004 + size * q.cos()), [1.0; 3])
    };
    sheet(m, [n, [8, 6, 3][lod]], 4, false, &wet);
}

#[cfg(test)]
mod tests {
    use crate::make;

    fn kv(s: &str) -> Vec<(String, String)> {
        let x = s.split_whitespace().filter_map(|x| x.split_once('='));
        x.map(|(a, b)| (a.into(), b.into())).collect()
    }

    #[test]
    fn iris_lies_behind_the_cornea() {
        for s in [
            "r=1 lids=false cornea=true",
            "r=1 lids=false cornea=true iris=0.8 look=amber",
            "r=1 lids=false cornea=true pupil=slit",
        ] {
            let f = make("eye", &kv(s)).expect(s);
            let front = |slot: &str| {
                let k = f.slots.iter().position(|x| *x == slot).expect(slot) as u16;
                let v = f.mesh.faces.iter().filter(move |f| f.mat_id == k);
                v.flat_map(|f| &f.verts)
                    .map(|v| -f.mesh.verts[*v].y)
                    .fold(f64::MIN, f64::max)
            };
            let (white, iris, cornea) = (front("white"), front("iris"), front("cornea"));
            assert!(
                cornea > 1.03 && iris < white + 0.02,
                "{s}: {white} {iris} {cornea}"
            );
        }
    }

    #[test]
    fn without_a_cornea_the_iris_bulges() {
        let f = make("eye", &kv("r=1 lids=false")).expect("eye");
        assert_eq!(f.slots, ["white"]);
        let front = f.mesh.verts.iter().map(|v| -v.y).fold(f64::MIN, f64::max);
        assert!(front > 1.03, "{front}");
    }

    #[test]
    fn faces_look_outwards() {
        for d in ["near", "mid", "far"] {
            let f = make("eye", &kv(&format!("r=1 lids=false detail={d}"))).expect(d);
            let m = &f.mesh;
            let out = (0..m.faces.len()).filter(|i| {
                let c = m.verts[m.faces[*i].verts[0]];
                let n = m.face_normal(*i);
                let iris = f.slots[m.faces[*i].mat_id as usize] == "iris";
                if iris {
                    n.y < 0.5
                } else {
                    n.x * c.x + n.y * c.y + n.z * c.z > 0.0
                }
            });
            assert!(out.count() * 100 > m.faces.len() * 98, "{d}");
        }
    }

    #[test]
    fn details_get_lighter() {
        let n = ["near", "mid", "far"].map(|d| {
            let m = make("eye", &kv(&format!("detail={d}"))).expect(d).mesh;
            m.faces.iter().map(|f| f.verts.len() - 2).sum::<usize>()
        });
        assert!(n[0] < 50_000 && n[1] * 4 < n[0] && n[2] * 3 < n[1], "{n:?}");
    }
}

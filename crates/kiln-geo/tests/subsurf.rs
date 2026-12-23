//! `subsurf=` against Blender's Subdivision Surface modifier (parity/subsurf.py), and what it does
//! with the rest of a mesh.
use kiln_geo::subsurf::{mesh, sharpness, Cage, Opts};
use kiln_ir::{MeshData, MorphData, PrimData};
use serde_json::Value;

type V3 = [f32; 3];

fn list<const N: usize>(v: &Value) -> Vec<[f32; N]> {
    let f = |r: &Value| std::array::from_fn(|k| r[k].as_f64().expect("a number") as f32);
    v.as_array().expect("a list").iter().map(f).collect()
}

/// Largest distance from a row of `a` to its nearest in `b`, by cells.
fn off<const N: usize>(a: &[[f32; N]], b: &[[f32; N]]) -> f32 {
    let key = |p: &[f32; N]| [p[0], p[1], p[2]].map(|x| (x * 50.0).floor() as i32);
    let mut cells: std::collections::HashMap<[i32; 3], Vec<usize>> = Default::default();
    for (i, p) in b.iter().enumerate() {
        cells.entry(key(p)).or_default().push(i);
    }
    let mut worst = 0f32;
    for p in a {
        let k = key(p);
        let mut best = 9.0f32;
        for m in 0..27 {
            let c = [k[0] + m % 3 - 1, k[1] + m / 3 % 3 - 1, k[2] + m / 9 - 1];
            for i in cells.get(&c).into_iter().flatten() {
                let d = (0..N).map(|j| (p[j] - b[*i][j]).abs()).fold(0f32, f32::max);
                best = best.min(d);
            }
        }
        if best > 1e-5 && std::env::var("KILN_SUBSURF_JSON").is_ok() {
            println!("  {p:?}: {best}");
        }
        worst = worst.max(best);
    }
    worst
}

fn compare(v: &Value) -> Vec<(String, u32, f32, f32)> {
    let mut o = vec![];
    for c in v["cases"].as_array().expect("cases") {
        let name = c["name"].as_str().expect("name").to_string();
        let faces: Vec<Vec<u32>> = c["faces"]
            .as_array()
            .expect("faces")
            .iter()
            .map(|f| {
                let f = f.as_array().expect("face");
                f.iter()
                    .map(|x| x.as_u64().expect("index") as u32)
                    .collect()
            })
            .collect();
        let pos: Vec<V3> = list(&c["pos"]);
        let mut cage = Cage::new(pos.clone(), &faces);
        let creased = !c["creases"].as_array().expect("creases").is_empty();
        for [a, b, w] in list::<3>(&c["creases"]) {
            cage.edge(a as u32, b as u32, sharpness(w));
        }
        let uv: Vec<[f32; 2]> = list(&c["uv"]);
        for l in c["levels"].as_array().expect("levels") {
            let n = l["n"].as_u64().expect("n") as u32;
            let want: Vec<V3> = list(&l["pos"]);
            let got = cage.refine(n);
            assert_eq!(got.pos.len(), want.len(), "{name} level {n}: vertices");
            assert_eq!(
                got.quads.len() as u64,
                l["faces"].as_u64().unwrap(),
                "{name}: faces"
            );
            let d = off(&got.pos, &want).max(off(&want, &got.pos));
            // UVs, through the whole mesh path
            let mut u = 0.0;
            if !uv.is_empty() && !creased {
                let mut p = PrimData::default();
                let mut k = 0;
                for f in &faces {
                    let b = p.positions.len() as u32;
                    for v in f {
                        p.positions.push(pos[*v as usize]);
                        p.uv0.push(uv[k]);
                        k += 1;
                    }
                    p.faces.push(f.len() as u32 - 2);
                    for j in 1..f.len() as u32 - 1 {
                        p.indices.extend([b, b + j, b + j + 1]);
                    }
                }
                let opts = Opts {
                    levels: n,
                    angle: 180.0,
                    crease: 1.0,
                };
                let m = mesh(&MeshData { prims: vec![p] }, opts).0;
                let p = &m.prims[0];
                let row = |i: usize| {
                    let (a, b) = (p.positions[i], p.uv0[i]);
                    [a[0], a[1], a[2], b[0], b[1]]
                };
                let g: Vec<[f32; 5]> = (0..p.positions.len()).map(row).collect();
                let w: Vec<[f32; 5]> = list(&l["loops"]);
                u = off(&g, &w).max(off(&w, &g));
            }
            o.push((name.clone(), n, d, u));
        }
    }
    o
}

#[test]
fn matches_blender() {
    let t = include_str!("data/subsurf.json");
    for (name, n, d, u) in compare(&serde_json::from_str(t).expect("json")) {
        println!("{name} level {n}: {d:.2e}, uv {u:.2e}");
        assert!(d < 1e-5, "{name} level {n}: {d}");
        assert!(u < 1e-5, "{name} level {n}: uv {u}");
    }
}

/// `KILN_SUBSURF_JSON=big.json cargo test -p kiln-geo --test subsurf -- --ignored --nocapture`
#[test]
#[ignore = "needs a dump from parity/subsurf.py"]
fn big_dump() {
    let f = std::env::var("KILN_SUBSURF_JSON").expect("KILN_SUBSURF_JSON");
    let t = std::fs::read_to_string(f).expect("dump");
    for (name, n, d, u) in compare(&serde_json::from_str(&t).expect("json")) {
        println!("{name} level {n}: {d:.2e}, uv {u:.2e}");
    }
}

fn quad_box() -> PrimData {
    // a cube, four vertices a face, as triangle pairs
    let mut p = PrimData::default();
    for a in 0..3 {
        for s in [-1.0f32, 1.0] {
            let b = p.positions.len() as u32;
            for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let mut q = [0.0; 3];
                (q[a], q[(a + 1) % 3], q[(a + 2) % 3]) = (s, u * s, v);
                p.positions.push(q);
                p.normals.push([0.0, 0.0, 1.0]);
            }
            p.indices.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
        }
    }
    p
}

fn opts(levels: u32) -> Opts {
    Opts {
        levels,
        angle: 180.0,
        crease: 1.0,
    }
}

#[test]
fn finds_the_quads_of_a_triangle_list() {
    let m = mesh(
        &MeshData {
            prims: vec![quad_box()],
        },
        opts(2),
    )
    .0;
    let p = &m.prims[0];
    // 6 faces x 16 quads, one welded vertex each: a closed surface
    assert_eq!((p.positions.len(), p.indices.len()), (98, 96 * 6));
    // normals point out and are unit length
    for (a, n) in p.positions.iter().zip(&p.normals) {
        let l = |v: &V3| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let d = a[0] * n[0] + a[1] * n[1] + a[2] * n[2];
        assert!((l(n) - 1.0).abs() < 1e-5 && d / l(a) > 0.9);
    }
}

#[test]
fn normals_are_those_of_the_limit() {
    // against the triangles of a much finer mesh, at the vertices both have
    for angle in [180.0, 60.0] {
        let d = MeshData {
            prims: vec![quad_box()],
        };
        let mut far = PrimData::default();
        std::mem::swap(
            &mut far,
            &mut mesh(&d, Opts { angle, ..opts(6) }).0.prims[0],
        );
        let near = mesh(&d, Opts { angle, ..opts(1) }).0.prims.remove(0);
        let n6: Vec<[f32; 6]> = {
            let mut sum = vec![[0f32; 3]; far.positions.len()];
            for t in far.indices.as_chunks::<3>().0 {
                let [a, b, c] = t.map(|i| far.positions[i as usize]);
                let (u, v) = (
                    [0, 1, 2].map(|k| b[k] - a[k]),
                    [0, 1, 2].map(|k| c[k] - a[k]),
                );
                for i in t {
                    for k in 0..3 {
                        sum[*i as usize][k] +=
                            u[(k + 1) % 3] * v[(k + 2) % 3] - u[(k + 2) % 3] * v[(k + 1) % 3];
                    }
                }
            }
            let unit = |s: &V3| {
                let l = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt();
                s.map(|x| x / l)
            };
            let row = |(p, s): (&V3, &V3)| {
                let n = unit(s);
                [p[0], p[1], p[2], n[0], n[1], n[2]]
            };
            far.positions.iter().zip(&sum).map(row).collect()
        };
        let row = |(p, n): (&V3, &V3)| [p[0], p[1], p[2], n[0], n[1], n[2]];
        let n1: Vec<[f32; 6]> = near.positions.iter().zip(&near.normals).map(row).collect();
        let d = off(&n1, &n6);
        assert!(d < 0.03, "crease angle {angle}: {d}");
    }
}

#[test]
fn an_angle_keeps_hard_edges() {
    let d = MeshData {
        prims: vec![quad_box()],
    };
    let keep = mesh(
        &d,
        Opts {
            angle: 30.0,
            ..opts(2)
        },
    )
    .0;
    // every edge of a cube is a fold of 90 degrees: it stays a cube, flat normals per side
    assert_eq!(keep.prims[0].positions.len(), 6 * 25);
    let far = |m: &MeshData| {
        let l = |v: &V3| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        m.prims[0].positions.iter().map(l).fold(0f32, f32::max)
    };
    assert!((far(&keep) - 3f32.sqrt()).abs() < 1e-6);
    // half a crease: rounded edges, much closer to the cube than the smooth blob
    let half = far(&mesh(
        &d,
        Opts {
            angle: 30.0,
            crease: 0.5,
            ..opts(3)
        },
    )
    .0);
    let blob = far(&mesh(&d, opts(3)).0);
    assert!(blob < 1.05 && half > 1.3 && half < 1.7, "{blob} {half}");
}

#[test]
fn skin_and_morphs_follow() {
    let mut p = quad_box();
    let n = p.positions.len();
    p.joints = vec![[4, 9, 0, 0]; n];
    p.weights = p
        .positions
        .iter()
        .map(|q| [0.5 + q[2] / 2.0, 0.5 - q[2] / 2.0, 0.0, 0.0])
        .collect();
    p.targets = vec![MorphData {
        positions: p.positions.iter().map(|q| [0.0, 0.0, q[2]]).collect(),
        ..Default::default()
    }];
    let plain = mesh(
        &MeshData {
            prims: vec![p.clone()],
        },
        opts(2),
    )
    .0;
    // a morph that is fully on, subdivided first or last, gives the same surface
    for (q, m) in p.positions.iter_mut().zip(&p.targets[0].positions) {
        q[2] += m[2];
    }
    p.targets.clear();
    let moved = mesh(&MeshData { prims: vec![p] }, opts(2)).0;
    let (a, b) = (&plain.prims[0], &moved.prims[0]);
    for i in 0..a.positions.len() {
        for k in 0..3 {
            let d = a.positions[i][k] + a.targets[0].positions[i][k] - b.positions[i][k];
            assert!(d.abs() < 1e-5, "{i}");
        }
        assert_eq!(a.joints.len(), a.positions.len());
        assert!((a.weights[i].iter().sum::<f32>() - 1.0).abs() < 1e-5);
        let (top, w) = (a.positions[i][2] > 0.1, a.weights[i][0]);
        assert!(
            !top || (a.joints[i][0] == 4 && w > 0.5),
            "{i}: {:?}",
            a.weights[i]
        );
    }
}

/// `cargo test --release -p kiln-geo --test subsurf -- --ignored --nocapture speed`: the numbers
/// in docs/GEO.md, next to parity/subsurf_time.py.
#[test]
#[ignore = "timing"]
fn speed() {
    let d = MeshData {
        prims: vec![quad_box()],
    };
    for n in 5..=10 {
        let mut best = f64::MAX;
        let mut quads = 0;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            let m = mesh(&d, opts(n)).0;
            best = best.min(t.elapsed().as_secs_f64() * 1000.0);
            quads = m.prims[0].indices.len() / 6;
        }
        println!("cube level {n}: {quads} quads {best:.1} ms");
    }
}

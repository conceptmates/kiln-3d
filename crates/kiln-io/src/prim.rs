//! Procedural primitives (Blender `primitive_*_add` shapes and defaults), generated Z-up with
//! normals, UVs and triangle indices. Cube and plane are flat; the rest are smooth-shaded.
use kiln_ir::{MeshData, Prim, PrimData};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

#[derive(Default)]
struct B {
    p: PrimData,
}

impl B {
    /// `uv` as in Blender, v up: a picture reads upright. The mesh keeps it as glTF, v from the top.
    fn v(&mut self, pos: [f32; 3], n: [f32; 3], uv: [f32; 2]) -> u32 {
        self.p.positions.push(pos);
        self.p.normals.push(n);
        self.p.uv0.push([uv[0], 1.0 - uv[1]]);
        self.p.positions.len() as u32 - 1
    }
    fn t(&mut self, a: u32, b: u32, c: u32) {
        self.p.indices.extend([a, b, c]);
    }
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l == 0.0 {
        v
    } else {
        v.map(|x| x / l)
    }
}

fn cube(size: f32) -> B {
    let h = size / 2.0;
    let mut b = B::default();
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
    ];
    for (n, u, v) in faces {
        let base = b.p.positions.len() as u32;
        for (su, sv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let pos = [0, 1, 2].map(|i| (n[i] + u[i] * su + v[i] * sv) * h);
            b.v(pos, n, [(su + 1.0) / 2.0, (sv + 1.0) / 2.0]);
        }
        b.t(base, base + 1, base + 2);
        b.t(base, base + 2, base + 3);
    }
    b
}

fn plane(size: f32) -> B {
    let h = size / 2.0;
    let mut b = B::default();
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        b.v(
            [x * h, y * h, 0.0],
            [0.0, 0.0, 1.0],
            [(x + 1.0) / 2.0, (y + 1.0) / 2.0],
        );
    }
    b.t(0, 1, 2);
    b.t(0, 2, 3);
    b
}

/// A flat shape in the XY plane facing +Z from a counter-clockwise outline that is star-shaped
/// from the origin: a fan from the centre, UVs across its bounds (as the plane's).
fn flat(o: Vec<[f32; 2]>) -> B {
    let mut b = B::default();
    let lo = [0, 1].map(|k| o.iter().map(|p| p[k]).fold(f32::MAX, f32::min));
    let hi = [0, 1].map(|k| o.iter().map(|p| p[k]).fold(f32::MIN, f32::max));
    let uv = |p: [f32; 2]| [0, 1].map(|k| (p[k] - lo[k]) / (hi[k] - lo[k]).max(1e-9));
    let c = b.v([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], uv([0.0, 0.0]));
    let n = o.len() as u32;
    for p in &o {
        b.v([p[0], p[1], 0.0], [0.0, 0.0, 1.0], uv(*p));
    }
    for i in 0..n {
        b.t(c, c + 1 + i, c + 1 + (i + 1) % n);
    }
    b
}

fn sphere(r: f32, seg: u32, rings: u32) -> B {
    let (seg, rings) = (seg.max(3), rings.max(2));
    let mut b = B::default();
    for i in 0..=rings {
        let th = PI * i as f32 / rings as f32;
        for j in 0..=seg {
            let ph = TAU * j as f32 / seg as f32;
            let n = [th.sin() * ph.cos(), th.sin() * ph.sin(), th.cos()];
            b.v(
                n.map(|x| x * r),
                n,
                [j as f32 / seg as f32, 1.0 - i as f32 / rings as f32],
            );
        }
    }
    for i in 0..rings {
        for j in 0..seg {
            let a = i * (seg + 1) + j;
            let c = a + seg + 1;
            if i != rings - 1 {
                b.t(a, c, c + 1);
            }
            if i != 0 {
                b.t(a, c + 1, a + 1);
            }
        }
    }
    b
}

fn ico(r: f32, subdiv: u32) -> B {
    let t = (1.0 + 5f32.sqrt()) / 2.0;
    let mut v: Vec<[f32; 3]> = [
        [-1.0, t, 0.0],
        [1.0, t, 0.0],
        [-1.0, -t, 0.0],
        [1.0, -t, 0.0],
        [0.0, -1.0, t],
        [0.0, 1.0, t],
        [0.0, -1.0, -t],
        [0.0, 1.0, -t],
        [t, 0.0, -1.0],
        [t, 0.0, 1.0],
        [-t, 0.0, -1.0],
        [-t, 0.0, 1.0],
    ]
    .map(norm)
    .to_vec();
    let mut f: Vec<[u32; 3]> = vec![
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];
    for _ in 1..subdiv.max(1) {
        let mut mid: HashMap<(u32, u32), u32> = HashMap::new();
        let mut m = |a: u32, b: u32, v: &mut Vec<[f32; 3]>| {
            *mid.entry((a.min(b), a.max(b))).or_insert_with(|| {
                let (p, q) = (v[a as usize], v[b as usize]);
                v.push(norm([0, 1, 2].map(|i| p[i] + q[i])));
                v.len() as u32 - 1
            })
        };
        let mut nf = Vec::with_capacity(f.len() * 4);
        for [a, b, c] in f {
            let (ab, bc, ca) = (m(a, b, &mut v), m(b, c, &mut v), m(c, a, &mut v));
            nf.extend([[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]);
        }
        f = nf;
    }
    let mut b = B::default();
    for n in &v {
        let uv = [0.5 + n[1].atan2(n[0]) / TAU, 0.5 + n[2].asin() / PI];
        b.v(n.map(|x| x * r), *n, uv);
    }
    for [a, c, d] in f {
        b.t(a, c, d);
    }
    b
}

fn cone(r1: f32, r2: f32, depth: f32, verts: u32) -> B {
    let n = verts.max(3);
    let h = depth / 2.0;
    let mut b = B::default();
    let slope = if depth != 0.0 { (r1 - r2) / depth } else { 0.0 };
    for j in 0..=n {
        let ph = TAU * j as f32 / n as f32;
        let (c, s) = (ph.cos(), ph.sin());
        let nn = norm([c, s, slope]);
        let u = j as f32 / n as f32;
        b.v([r1 * c, r1 * s, -h], nn, [u, 0.0]);
        b.v([r2 * c, r2 * s, h], nn, [u, 1.0]);
    }
    for j in 0..n {
        let (b0, t0, b1, t1) = (2 * j, 2 * j + 1, 2 * j + 2, 2 * j + 3);
        if r1 > 0.0 {
            b.t(b0, b1, t1);
        }
        if r2 > 0.0 {
            b.t(b0, t1, t0);
        }
    }
    for (r, z, nz) in [(r1, -h, -1.0f32), (r2, h, 1.0)] {
        if r <= 0.0 {
            continue;
        }
        let c = b.v([0.0, 0.0, z], [0.0, 0.0, nz], [0.5, 0.5]);
        let first = c + 1;
        for j in 0..n {
            let ph = TAU * j as f32 / n as f32;
            b.v(
                [r * ph.cos(), r * ph.sin(), z],
                [0.0, 0.0, nz],
                // not mirrored, seen from below either
                [0.5 + nz * ph.cos() / 2.0, 0.5 + ph.sin() / 2.0],
            );
        }
        for j in 0..n {
            let (a, d) = (first + j, first + (j + 1) % n);
            if nz > 0.0 {
                b.t(c, a, d);
            } else {
                b.t(c, d, a);
            }
        }
    }
    b
}

fn torus(r: f32, minor: f32, seg: u32, rings: u32) -> B {
    let (seg, rings) = (seg.max(3), rings.max(3));
    let mut b = B::default();
    for i in 0..=seg {
        let u = TAU * i as f32 / seg as f32;
        for j in 0..=rings {
            let v = TAU * j as f32 / rings as f32;
            let n = [v.cos() * u.cos(), v.cos() * u.sin(), v.sin()];
            let pos = [
                r * u.cos() + minor * n[0],
                r * u.sin() + minor * n[1],
                minor * n[2],
            ];
            b.v(pos, n, [i as f32 / seg as f32, j as f32 / rings as f32]);
        }
    }
    let w = rings + 1;
    for i in 0..seg {
        for j in 0..rings {
            let a = i * w + j;
            b.t(a, a + w, a + w + 1);
            b.t(a, a + w + 1, a + 1);
        }
    }
    b
}

/// Generate a primitive's mesh (one triangle primitive, Z-up).
///
/// ```
/// let m = kiln_io::prim::build(&kiln_ir::Prim::Cube { size: 2.0 });
/// assert_eq!((m.prims[0].positions.len(), m.prims[0].indices.len()), (24, 36));
/// let s = kiln_io::prim::build(&kiln_ir::Prim::default_of("sphere").unwrap());
/// assert!(s.prims[0].positions.iter().all(|p| ((p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt() - 1.0).abs() < 1e-5));
/// ```
pub fn build(p: &Prim) -> MeshData {
    let b = match *p {
        Prim::Cube { size } => cube(size),
        Prim::Plane { size } => plane(size),
        Prim::Sphere { r, seg, rings } => sphere(r, seg, rings),
        Prim::Ico { r, subdiv } => ico(r, subdiv),
        Prim::Cylinder { r, depth, verts } => cone(r, r, depth, verts),
        Prim::Cone {
            r1,
            r2,
            depth,
            verts,
        } => cone(r1, r2, depth, verts),
        Prim::Torus {
            r,
            minor,
            seg,
            rings,
        } => torus(r, minor, seg, rings),
        Prim::Star { r, inner, points } => {
            let n = points.max(2) * 2;
            flat(
                (0..n)
                    .map(|i| {
                        let a = PI / 2.0 + TAU * i as f32 / n as f32;
                        let rr = if i % 2 == 1 { r * inner } else { r };
                        [rr * a.cos(), rr * a.sin()]
                    })
                    .collect(),
            )
        }
        Prim::Poly { r, sides } => {
            let n = sides.max(3);
            flat(
                (0..n)
                    .map(|i| {
                        let a = PI / 2.0 + TAU * i as f32 / n as f32;
                        [r * a.cos(), r * a.sin()]
                    })
                    .collect(),
            )
        }
        Prim::Rrect { w, h, round } => {
            let rr = round.clamp(0.0, w.min(h) / 2.0);
            let (hx, hy) = (w / 2.0 - rr, h / 2.0 - rr);
            let mut o = vec![];
            for (k, (cx, cy)) in [(hx, hy), (-hx, hy), (-hx, -hy), (hx, -hy)]
                .into_iter()
                .enumerate()
            {
                let steps = if rr > 0.0 { 8 } else { 0 };
                for j in 0..=steps {
                    let a = PI / 2.0 * (k as f32 + j as f32 / steps.max(1) as f32);
                    o.push([cx + rr * a.cos(), cy + rr * a.sin()]);
                    if steps == 0 {
                        break;
                    }
                }
            }
            flat(o)
        }
    };
    MeshData { prims: vec![b.p] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri_normal(p: &PrimData, t: usize) -> [f32; 3] {
        let [a, b, c] = [0, 1, 2].map(|k| p.positions[p.indices[t * 3 + k] as usize]);
        let (u, v) = (
            [0, 1, 2].map(|i| b[i] - a[i]),
            [0, 1, 2].map(|i| c[i] - a[i]),
        );
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    }

    #[test]
    fn all_prims_wind_outward() {
        for name in Prim::NAMES {
            let p = &build(&Prim::default_of(name).unwrap()).prims[0];
            assert!(!p.indices.is_empty(), "{name}");
            for t in 0..p.indices.len() / 3 {
                let n = tri_normal(p, t);
                let vn = p.normals[p.indices[t * 3] as usize];
                let d = n[0] * vn[0] + n[1] * vn[1] + n[2] * vn[2];
                assert!(d > -1e-6, "{name} triangle {t} winds inward");
            }
        }
        assert_eq!(
            build(&Prim::Ico { r: 1.0, subdiv: 2 }).prims[0]
                .positions
                .len(),
            42
        );
    }
}

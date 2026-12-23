//! A [`Model`] as OBJ (+ MTL and textures), STL or PLY: its meshes where they stand, at rest.
use crate::model::*;
use crate::{err, Error};
use std::fmt::Write;

/// Extensions [`write()`] makes.
pub const WRITES: [&str; 3] = ["obj", "stl", "ply"];

fn srgb(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

/// Every mesh in the world: node name, triangles moved to their place.
fn placed(m: &Model) -> Vec<(&str, Vec<Prim>)> {
    let mut out = vec![];
    for (i, n) in m.nodes.iter().enumerate() {
        let Some(mesh) = n.mesh.and_then(|x| m.meshes.get(x)) else { continue };
        let w = m.world(i);
        let at = |v: V3, k: f64| -> V3 {
            std::array::from_fn(|r| {
                (w[r][0] * f64::from(v[0]) + w[r][1] * f64::from(v[1]) + w[r][2] * f64::from(v[2]) + w[r][3] * k) as f32
            })
        };
        let r = |r: usize| [w[r][0], w[r][1], w[r][2]];
        let c = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        // normals turn with the cofactors, so a stretched mesh keeps right ones
        let co = [c(r(1), r(2)), c(r(2), r(0)), c(r(0), r(1))];
        let flip = (0..3).map(|k| w[0][k] * co[0][k]).sum::<f64>() < 0.0;
        let prims = mesh.prims.iter().map(|p| {
            let mut q = p.clone();
            q.pos = p.pos.iter().map(|v| at(*v, 1.0)).collect();
            let turn = |v: &V3| {
                let v: V3 = std::array::from_fn(|i| (0..3).map(|k| co[i][k] as f32 * v[k]).sum());
                crate::mesh::unit(if flip { v.map(|x| -x) } else { v })
            };
            q.nor = p.nor.iter().map(turn).collect();
            if flip {
                q.idx.as_chunks_mut::<3>().0.iter_mut().for_each(|t| t.swap(1, 2));
            }
            q
        });
        out.push((n.name.as_str(), prims.collect()));
    }
    out
}

/// The files of `m` as `kind` (`obj`, `stl`, `ply`), names starting with `stem`; the first one is the mesh.
///
/// OBJ keeps glTF's axes (Y up, metres). PLY has Z up and metres, STL Z up and millimetres, as printers read it.
pub fn write(m: &Model, kind: &str, stem: &str) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let all = placed(m);
    let prims = || all.iter().flat_map(|a| &a.1);
    let tris: usize = prims().map(|p| p.idx.len() / 3).sum();
    if tris == 0 {
        return err("no meshes to write");
    }
    let z = |v: V3| [v[0], -v[2], v[1]];
    match kind {
        "stl" => {
            let mut b = vec![0u8; 80];
            b[..9].copy_from_slice(b"kiln (mm)");
            b.extend((tris as u32).to_le_bytes());
            for p in prims() {
                for t in p.idx.as_chunks::<3>().0 {
                    let v = t.map(|i| z(p.pos[i as usize]).map(|x| x * 1000.0));
                    let n = crate::mesh::unit(crate::mesh::cross(crate::mesh::sub(v[1], v[0]), crate::mesh::sub(v[2], v[0])));
                    for x in [n, v[0], v[1], v[2]].iter().flatten() {
                        b.extend(x.to_le_bytes());
                    }
                    b.extend([0, 0]);
                }
            }
            Ok(vec![(format!("{stem}.stl"), b)])
        }
        "ply" => {
            let n: usize = prims().map(|p| p.pos.len()).sum();
            let mut b = format!(
                "ply\nformat binary_little_endian 1.0\ncomment kiln, metres, Z up\nelement vertex {n}\nproperty float x\nproperty float y\nproperty float z\nproperty float nx\nproperty float ny\nproperty float nz\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face {tris}\nproperty list uchar uint vertex_indices\nend_header\n"
            )
            .into_bytes();
            for p in prims() {
                let base = p.mat.and_then(|i| m.mats.get(i)).map_or([0.8, 0.8, 0.8, 1.0], |x| x.base);
                for (i, v) in p.pos.iter().enumerate() {
                    for x in z(*v).into_iter().chain(z(p.nor.get(i).copied().unwrap_or([0.0, 1.0, 0.0]))) {
                        b.extend(x.to_le_bytes());
                    }
                    let c = p.col.get(i).copied().unwrap_or([1.0; 4]);
                    b.extend((0..3).map(|k| srgb(base[k] * c[k])));
                }
            }
            let mut from = 0;
            for p in prims() {
                for t in p.idx.as_chunks::<3>().0 {
                    b.push(3);
                    t.iter().for_each(|i| b.extend((i + from).to_le_bytes()));
                }
                from += p.pos.len() as u32;
            }
            Ok(vec![(format!("{stem}.ply"), b)])
        }
        "obj" => Ok(obj(m, &all, stem)),
        k => err(format!("{k}: not one of {}", WRITES.join(", "))),
    }
}

fn obj(m: &Model, all: &[(&str, Vec<Prim>)], stem: &str) -> Vec<(String, Vec<u8>)> {
    let word = |s: &str| s.split_whitespace().collect::<Vec<_>>().join("_");
    let mut o = format!("# kiln, metres, Y up\nmtllib {}.mtl\n", word(stem));
    let (mut v, mut t, mut n) = (1, 1, 1);
    for (name, prims) in all {
        let _ = writeln!(o, "o {}", word(name));
        for p in prims {
            for (i, x) in p.pos.iter().enumerate() {
                let _ = write!(o, "v {} {} {}", x[0], x[1], x[2]);
                if let Some(c) = p.col.get(i) {
                    let c = [c[0], c[1], c[2]].map(|c| f32::from(srgb(c)) / 255.0);
                    let _ = write!(o, " {:.4} {:.4} {:.4}", c[0], c[1], c[2]);
                }
                o.push('\n');
            }
            p.uv.iter().for_each(|x| {
                let _ = writeln!(o, "vt {} {}", x[0], 1.0 - x[1]);
            });
            p.nor.iter().for_each(|x| {
                let _ = writeln!(o, "vn {:.5} {:.5} {:.5}", x[0], x[1], x[2]);
            });
            if let Some(x) = p.mat.and_then(|i| m.mats.get(i)) {
                let _ = writeln!(o, "usemtl {}", word(&x.name));
            }
            for f in p.idx.as_chunks::<3>().0 {
                o.push('f');
                for i in f.map(|i| i as usize) {
                    let _ = match (p.uv.is_empty(), p.nor.is_empty()) {
                        (true, true) => write!(o, " {}", v + i),
                        (false, true) => write!(o, " {}/{}", v + i, t + i),
                        (true, false) => write!(o, " {}//{}", v + i, n + i),
                        (false, false) => write!(o, " {}/{}/{}", v + i, t + i, n + i),
                    };
                }
                o.push('\n');
            }
            (v, t, n) = (v + p.pos.len(), t + p.uv.len(), n + p.nor.len());
        }
    }
    let file = |i: usize| {
        let x = &m.images[i];
        let e = x.mime.strip_prefix("image/").unwrap_or("png").replace("jpeg", "jpg");
        format!("{}_{i}.{e}", word(stem))
    };
    let mut l = String::from("# kiln\n");
    for x in &m.mats {
        let _ = writeln!(l, "newmtl {}\nKd {} {} {}\nd {}\nNs {}\nPr {}\nPm {}", word(&x.name), x.base[0], x.base[1], x.base[2], x.base[3], (1.0 - x.rough).powi(2) * 1000.0, x.rough, x.metal);
        if x.emit != [0.0; 3] {
            let _ = writeln!(l, "Ke {} {} {}", x.emit[0], x.emit[1], x.emit[2]);
        }
        for (k, t) in [("map_Kd", x.base_tex), ("norm", x.normal_tex), ("map_Ke", x.emit_tex)] {
            if let Some(t) = t {
                let _ = writeln!(l, "{k} {}", file(t));
            }
        }
    }
    let mut out = vec![(format!("{stem}.obj"), o.into_bytes()), (format!("{}.mtl", word(stem)), l.into_bytes())];
    let used = |i: usize| m.mats.iter().any(|x| [x.base_tex, x.normal_tex, x.emit_tex].contains(&Some(i)));
    out.extend(m.images.iter().enumerate().filter(|(i, _)| used(*i)).map(|(i, x)| (file(i), x.bytes.clone())));
    out
}

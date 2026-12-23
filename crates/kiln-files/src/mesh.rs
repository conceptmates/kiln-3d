//! Polygons to triangles, and normals for files without them.
use crate::model::{Prim, V3};
use std::collections::HashMap;

pub fn sub(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] - b[i])
}
pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn unit(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l > 0.0 && l.is_finite() {
        a.map(|x| x / l)
    } else {
        [0.0, 1.0, 0.0]
    }
}

/// More corners than this and a polygon is cut as a fan: cutting ears takes the square of them.
const EARS: usize = 2000;

/// Triangles of a polygon, as indices into it.
pub fn triangles(p: &[V3]) -> Vec<[usize; 3]> {
    let n = p.len();
    let fan = || (1..n.max(2) - 1).map(|i| [0, i, i + 1]).collect::<Vec<_>>();
    if n <= 3 || n > EARS {
        return fan();
    }
    let mut nor = [0f32; 3];
    for i in 0..n {
        let c = cross(sub(p[i], p[0]), sub(p[(i + 1) % n], p[0]));
        nor = std::array::from_fn(|k| nor[k] + c[k]);
    }
    if dot(nor, nor) <= 0.0 || !dot(nor, nor).is_finite() {
        return fan();
    }
    let turn = |a: usize, b: usize, c: usize| dot(cross(sub(p[b], p[a]), sub(p[c], p[a])), nor);
    if (0..n).all(|i| turn(i, (i + 1) % n, (i + 2) % n) > 0.0) {
        if n == 4 {
            let d = |a: usize, b: usize| dot(sub(p[a], p[b]), sub(p[a], p[b]));
            if d(1, 3) < d(0, 2) {
                return vec![[0, 1, 3], [1, 2, 3]];
            }
        }
        return fan();
    }
    let mut v: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    while v.len() > 3 {
        let m = v.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (v[(i + m - 1) % m], v[i], v[(i + 1) % m]);
            turn(a, b, c) > 0.0
                && v.iter().filter(|x| **x != a && **x != b && **x != c).all(|&x| {
                    turn(a, b, x) < 0.0 || turn(b, c, x) < 0.0 || turn(c, a, x) < 0.0
                })
        });
        // a polygon that crosses itself has no ear left: cut anywhere, so it ends
        let i = ear.unwrap_or(1);
        out.push([v[(i + m - 1) % m], v[i], v[(i + 1) % m]]);
        v.remove(i);
    }
    out.push([v[0], v[1], v[2]]);
    out
}

/// Normals for a mesh without them: soft where faces meet at less than `deg`, hard edges above.
/// Corners at the same place are one point, as in an STL.
pub fn normals(p: &mut Prim, deg: f32) {
    let cos = deg.to_radians().cos();
    let face: Vec<V3> = p
        .idx
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| cross(sub(p.pos[t[1] as usize], p.pos[t[0] as usize]), sub(p.pos[t[2] as usize], p.pos[t[0] as usize])))
        .collect();
    let mut place: HashMap<[u32; 3], u32> = HashMap::new();
    let at: Vec<u32> = p
        .pos
        .iter()
        .map(|v| {
            let n = place.len() as u32;
            *place.entry(v.map(|x| (x + 0.0).to_bits())).or_insert(n)
        })
        .collect();
    let mut faces: Vec<Vec<u32>> = vec![vec![]; place.len()];
    for (c, i) in p.idx.iter().enumerate() {
        faces[at[*i as usize] as usize].push((c / 3) as u32);
    }
    let old = std::mem::take(p);
    let mut seen: HashMap<(u32, [i32; 3]), u32> = HashMap::new();
    for (c, i) in old.idx.iter().enumerate() {
        let i = *i as usize;
        let own = unit(face[c / 3]);
        let mut n = [0f32; 3];
        let around = &faces[at[i] as usize];
        // a hub of thousands of faces (a cone's tip) takes its own face
        for f in around.iter().take(256) {
            let g = face[*f as usize];
            if dot(unit(g), own) >= cos {
                n = std::array::from_fn(|k| n[k] + g[k]);
            }
        }
        let n = if around.len() > 256 || dot(n, n) == 0.0 { own } else { unit(n) };
        let key = (i as u32, n.map(|x| (x * 1000.0).round() as i32));
        let new = p.pos.len() as u32;
        let id = *seen.entry(key).or_insert(new);
        if id == new {
            p.pos.push(old.pos[i]);
            p.nor.push(n);
            if !old.uv.is_empty() {
                p.uv.push(old.uv[i]);
            }
            if !old.col.is_empty() {
                p.col.push(old.col[i]);
            }
        }
        p.idx.push(id);
    }
    p.mat = old.mat;
}

/// Where the parts of a mesh are, longest side first.
pub fn longest(p: &[V3]) -> f32 {
    let mut b = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for v in p {
        for k in 0..3 {
            b[0][k] = b[0][k].min(v[k]);
            b[1][k] = b[1][k].max(v[k]);
        }
    }
    (0..3).map(|k| b[1][k] - b[0][k]).fold(0.0, f32::max)
}

/// File units with `up` to metres with Y up.
pub fn place(v: V3, up: crate::Up, scale: f32) -> V3 {
    let v = v.map(|x| x * scale);
    match up {
        crate::Up::Y => v,
        crate::Up::Z => [v[0], v[2], -v[1]],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(p: &[V3], t: &[[usize; 3]]) -> f32 {
        t.iter().map(|t| cross(sub(p[t[1]], p[t[0]]), sub(p[t[2]], p[t[0]]))[2] / 2.0).sum()
    }

    #[test]
    fn a_hollow_polygon_is_cut_right() {
        // an L: area 3, a fan from its first corner would cover more
        let l = [[2.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 2.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
        let t = triangles(&l);
        assert_eq!(t.len(), 4);
        assert!((area(&l, &t) - 3.0).abs() < 1e-6);
        assert!(t.iter().all(|t| area(&l, &[*t]) > 0.0));
        assert_eq!(triangles(&[[0.0; 3]; 7]).len(), 5);
        assert!(triangles(&[[0.0; 3]; 2]).is_empty());
    }

    #[test]
    fn a_box_keeps_its_edges() {
        let mut p = Prim {
            pos: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            idx: vec![0, 1, 2, 1, 0, 3],
            ..Default::default()
        };
        normals(&mut p, 30.0);
        assert_eq!((p.pos.len(), p.idx.len()), (6, 6));
        normals(&mut p, 180.0);
        assert_eq!(p.pos.len(), 6);
        assert!(p.nor[0][1].abs() > 0.1);
    }
}

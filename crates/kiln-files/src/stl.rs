//! STL, binary and text.
use crate::mesh;
use crate::model::*;
use crate::{err, Error, Opts, Up};

/// Longer than this in file units and an STL is taken as millimetres: the format has no unit, printers use mm.
const MM: f32 = 10.0;

pub fn read(b: &[u8], o: &Opts) -> Result<Model, Error> {
    let count = b.get(80..84).map(|n| u32::from_le_bytes([n[0], n[1], n[2], n[3]]) as usize);
    // a text file starts with `solid`, but so do some binary ones: the size decides
    let whole = count.is_some_and(|n| n.checked_mul(50).and_then(|x| x.checked_add(84)).is_some_and(|x| x <= b.len()));
    let text = b.trim_ascii_start().starts_with(b"solid") && b.windows(5).take(4096).any(|w| w == b"facet");
    let mut pos: Vec<V3> = vec![];
    if text {
        let t = String::from_utf8_lossy(b);
        for (i, l) in t.lines().enumerate() {
            let Some(r) = l.trim_start().strip_prefix("vertex") else { continue };
            let mut it = r.split_whitespace().map(|x| x.parse::<f32>().ok().filter(|x| x.is_finite()));
            match (it.next().flatten(), it.next().flatten(), it.next().flatten()) {
                (Some(x), Some(y), Some(z)) => pos.push([x, y, z]),
                _ => return err(format!("line {}: vertex needs 3 numbers", i + 1)),
            }
        }
        if !pos.len().is_multiple_of(3) {
            return err("the last triangle is cut off");
        }
    } else {
        let n = count.ok_or(Error("not an STL file (too short)".into()))?;
        if !whole {
            return err(format!("cut off or not an STL file: it says {n} triangles but holds {}", b.len().saturating_sub(84) / 50));
        }
        pos.reserve(n * 3);
        for t in b[84..84 + n * 50].as_chunks::<50>().0 {
            for v in t[12..48].as_chunks::<12>().0 {
                let f = |i: usize| f32::from_le_bytes([v[i], v[i + 1], v[i + 2], v[i + 3]]);
                pos.push([f(0), f(4), f(8)]);
            }
        }
        if pos.iter().flatten().any(|x| !x.is_finite()) {
            return err("points that are not numbers");
        }
    }
    if pos.is_empty() {
        return err("no triangles in it");
    }
    let mut m = Model::default();
    let long = mesh::longest(&pos);
    let scale = match o.scale {
        Some(s) => s as f32,
        None if long > MM => {
            m.notes.push(format!("an STL has no unit: {long:.0} long, taken as millimetres (scale=1 for metres)"));
            0.001
        }
        None => 1.0,
    };
    let up = o.up.unwrap_or(Up::Z);
    let mut p = Prim { idx: (0..pos.len() as u32).collect(), ..Default::default() };
    p.pos = pos.into_iter().map(|v| mesh::place(v, up, scale)).collect();
    weld(&mut p);
    mesh::normals(&mut p, 30.0);
    one(&mut m, &o.name, p);
    Ok(m)
}

/// Corners at the same place become one.
fn weld(p: &mut Prim) {
    let mut seen = std::collections::HashMap::new();
    let mut pos = vec![];
    for i in &mut p.idx {
        let v = p.pos[*i as usize];
        *i = *seen.entry(v.map(|x| (x + 0.0).to_bits())).or_insert_with(|| {
            pos.push(v);
            pos.len() as u32 - 1
        });
    }
    p.pos = pos;
}

/// The only mesh of a file, on one node.
pub fn one(m: &mut Model, name: &str, p: Prim) {
    let name = if name.is_empty() { "mesh" } else { name };
    let mut n = Node::new(name);
    n.mesh = Some(m.meshes.len());
    m.nodes.push(n);
    m.meshes.push(Mesh { name: name.into(), prims: vec![p], targets: vec![] });
}

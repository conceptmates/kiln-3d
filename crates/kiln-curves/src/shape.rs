//! Triangles while they are made: corners know their point, so edges can be round or sharp.
use crate::path::{add, cross, dot, len, mul, sub, unit, D3};
use kiln_ir::PrimData;
use std::collections::HashMap;

/// Folds up to this angle look round, sharper ones are edges.
const CREASE: f64 = 0.766; // 40 degrees

#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub pos: Vec<D3>,
    /// Point and UV of each corner, three to a triangle.
    pub tri: Vec<[(u32, [f32; 2]); 3]>,
}

impl Shape {
    pub fn point(&mut self, p: D3) -> u32 {
        self.pos.push(p);
        self.pos.len() as u32 - 1
    }

    pub fn quad(&mut self, q: [(u32, [f32; 2]); 4]) {
        self.tri.push([q[0], q[1], q[2]]);
        self.tri.push([q[0], q[2], q[3]]);
    }

    /// Turn every triangle round.
    pub fn flip(&mut self) {
        self.tri.iter_mut().for_each(|t| t.swap(1, 2));
    }

    /// Points at the same place become one, triangles without area go.
    fn weld(&mut self) {
        let far = self.pos.iter().flatten().fold(1e-9f64, |m, v| m.max(v.abs()));
        let mut at = HashMap::new();
        let mut to = vec![0; self.pos.len()];
        for (i, p) in self.pos.iter().enumerate() {
            to[i] = *at.entry(p.map(|v| (v / far * 1e7).round() as i64)).or_insert(i as u32);
        }
        for c in self.tri.iter_mut().flatten() {
            c.0 = to[c.0 as usize];
        }
        self.tri.retain(|t| t[0].0 != t[1].0 && t[1].0 != t[2].0 && t[0].0 != t[2].0);
    }

    /// With normals.
    pub fn prim(mut self) -> PrimData {
        self.weld();
        let at = |c: (u32, [f32; 2])| self.pos[c.0 as usize];
        // twice the area, along the normal
        let face: Vec<D3> = self.tri.iter().map(|t| cross(sub(at(t[1]), at(t[0])), sub(at(t[2]), at(t[0])))).collect();
        let mut round: Vec<Vec<(u32, f64)>> = vec![vec![]; self.pos.len()];
        for (i, t) in self.tri.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (unit(sub(at(t[(k + 1) % 3]), at(t[k]))), unit(sub(at(t[(k + 2) % 3]), at(t[k]))));
                round[t[k].0 as usize].push((i as u32, dot(a, b).clamp(-1.0, 1.0).acos()));
            }
        }
        let mut o = PrimData { mode: 4, ..Default::default() };
        let mut seen: HashMap<(u32, [i32; 3], [u32; 2]), u32> = HashMap::new();
        for (i, t) in self.tri.iter().enumerate() {
            let n = unit(face[i]);
            if len(n) == 0.0 {
                continue;
            }
            for c in t {
                let near = round[c.0 as usize].iter().filter(|(j, _)| dot(unit(face[*j as usize]), n) >= CREASE);
                let s = unit(near.fold([0.0; 3], |s, (j, w)| add(s, mul(unit(face[*j as usize]), *w))));
                let s = if len(s) > 0.0 { s } else { n };
                let k = (c.0, s.map(|v| (v * 1e4).round() as i32), c.1.map(f32::to_bits));
                let id = *seen.entry(k).or_insert_with(|| {
                    o.positions.push(self.pos[c.0 as usize].map(|v| v as f32));
                    o.normals.push(s.map(|v| v as f32));
                    o.uv0.push(c.1);
                    o.positions.len() as u32 - 1
                });
                o.indices.push(id);
            }
        }
        o
    }
}

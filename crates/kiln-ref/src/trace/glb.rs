// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The drawings as one GLB: a node for each, colours at the corners, no light on them.
use serde_json::{json, Value};

/// One drawing. In parts, so that the numbers of their corners stay short: triangles are half of the file.
#[derive(Clone, Debug, Default)]
pub struct Body {
    pub name: String,
    pub parts: Vec<Part>,
}

/// Metres with z up, colours as light.
#[derive(Clone, Debug, Default)]
pub struct Part {
    pub at: Vec<[f32; 3]>,
    pub color: Vec<[u16; 4]>,
    pub tri: Vec<[u32; 3]>,
}

/// Corners that numbers of 16 bits can name; the last one of them is none in a glTF.
const SHORT: usize = 65535;

impl Body {
    /// The part that takes this many more corners, and the number of its next one.
    pub fn room(&mut self, more: usize) -> (&mut Part, u32) {
        if self.parts.last().is_none_or(|p| p.at.len() + more > SHORT) {
            self.parts.push(Part::default());
        }
        let last = self.parts.len() - 1;
        let first = self.parts[last].at.len() as u32;
        (&mut self.parts[last], first)
    }
}

/// All of them as the bytes of a file.
pub fn glb(all: &[Body]) -> Vec<u8> {
    let mut bin: Vec<u8> = vec![];
    let (mut views, mut acc, mut meshes, mut nodes): (Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>) = Default::default();
    for b in all {
        let mut parts = vec![];
        for p in &b.parts {
            let at: Vec<[f32; 3]> = p.at.iter().map(|p| [p[0], p[2], -p[1]]).collect();
            let end = |f: fn(f32, f32) -> f32, from: f32| at.iter().fold([from; 3], |m, p| std::array::from_fn(|k| f(m[k], p[k])));
            let first = acc.len();
            let mut put = |bytes: Vec<u8>, target: u32, mut a: Value| {
                views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len(), "target": target}));
                bin.extend(bytes);
                bin.resize(bin.len().next_multiple_of(4), 0);
                a["bufferView"] = json!(views.len() - 1);
                acc.push(a);
            };
            let (lo, hi) = (end(f32::min, f32::MAX), end(f32::max, f32::MIN));
            put(at.as_flattened().iter().flat_map(|x| x.to_le_bytes()).collect(), 34962, json!({"componentType": 5126, "count": at.len(), "type": "VEC3", "min": lo, "max": hi}));
            put(p.color.as_flattened().iter().flat_map(|x| x.to_le_bytes()).collect(), 34962, json!({"componentType": 5123, "normalized": true, "count": at.len(), "type": "VEC4"}));
            let short = at.len() <= SHORT;
            let tri = p.tri.as_flattened();
            let bytes = if short { tri.iter().flat_map(|x| (*x as u16).to_le_bytes()).collect() } else { tri.iter().flat_map(|x| x.to_le_bytes()).collect() };
            put(bytes, 34963, json!({"componentType": if short { 5123 } else { 5125 }, "count": tri.len(), "type": "SCALAR"}));
            parts.push(json!({"attributes": {"POSITION": first, "COLOR_0": first + 1}, "indices": first + 2, "material": 0}));
        }
        meshes.push(json!({"name": b.name, "primitives": parts}));
        nodes.push(json!({"name": b.name, "mesh": meshes.len() - 1}));
    }
    let root = json!({
        "asset": {"version": "2.0", "generator": concat!("kiln ", env!("CARGO_PKG_VERSION"))},
        "scene": 0, "scenes": [{"nodes": (0..nodes.len()).collect::<Vec<_>>()}], "nodes": nodes, "meshes": meshes,
        "materials": [{"name": "Drawn", "doubleSided": true, "extensions": {"KHR_materials_unlit": {}},
            "pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 1}}],
        "extensionsUsed": ["KHR_materials_unlit"], "accessors": acc, "bufferViews": views, "buffers": [{"byteLength": bin.len()}]
    });
    let mut text = root.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut out = b"glTF".to_vec();
    out.extend([2, (12 + 8 + text.len() + 8 + bin.len()) as u32, text.len() as u32].iter().flat_map(|x| x.to_le_bytes()));
    out.extend(b"JSON");
    out.extend(text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    out
}

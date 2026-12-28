//! A game file for loaders that know more than plain glTF: three.js and Babylon.js (`for=three` of [`crate::game`]).
//!
//! Points become whole numbers of two bytes (`KHR_mesh_quantization`), copies of one thing a list of places at one node
//! (`EXT_mesh_gpu_instancing`), PNG pictures WebP without loss (`EXT_texture_webp`). Both loaders read all three by themselves:
//! a page needs no decoder for them and no other script.
use crate::conv;
use crate::export::Parts;
use kiln_ir::Transform;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The extension that lets a mesh hold whole numbers.
const WHOLE: &str = "KHR_mesh_quantization";
/// The extension that shows the mesh of a node at many places.
pub(crate) const LISTS: &str = "EXT_mesh_gpu_instancing";
const WEBP: &str = "EXT_texture_webp";

/// Metres: a point may be half as far off. Two things a millimetre apart, a poster and its wall, stay two.
const FINE: f64 = 5e-4;

/// All nodes, by their number in the file, that show the same mesh or one that stands in for it far away.
pub(crate) struct Kin {
    pub nodes: Vec<usize>,
    /// The largest size it is shown in.
    pub scale: f64,
}

/// Nodes that show their mesh at many places.
pub(crate) struct Many {
    pub nodes: Vec<usize>,
    pub at: Vec<Transform>,
}

/// From one whole number to the next, for something so wide: 1, 2 or 5 with zeros. Sizes in whole millimetres are then hit
/// exactly, so that two things that touch still do.
fn step(wide: f64) -> f64 {
    // one less than fit: the lowest point lies up to a step above the first number
    let least = wide.max(1e-4) / 65_534.0;
    let ten = 10f64.powi(least.log10().floor() as i32);
    [1.0, 2.0, 5.0, 10.0].map(|k| clean(k * ten)).into_iter().find(|s| *s >= least).unwrap_or(10.0 * ten)
}

/// The numbers of an accessor as they lie in its buffer.
fn floats(p: &Parts, a: usize) -> Option<(usize, usize, Vec<f32>)> {
    let acc = &p.root["accessors"][a];
    if acc["componentType"] != 5126 {
        return None;
    }
    let v = acc["bufferView"].as_u64()? as usize;
    let b = p.root["bufferViews"][v]["buffer"].as_u64()? as usize;
    Some((v, b, p.bufs[b].as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()))
}

/// Puts whole numbers in the place of an accessor's own: `wide` bytes from one point to the next.
fn swap(p: &mut Parts, a: usize, (v, b): (usize, usize), kind: u32, wide: usize, bytes: Vec<u8>) {
    p.root["accessors"][a]["componentType"] = json!(kind);
    p.root["bufferViews"][v]["byteLength"] = json!(bytes.len());
    p.root["bufferViews"][v]["byteStride"] = json!(wide);
    p.bufs[b] = bytes;
}

/// The parts of a mesh.
fn prims(root: &Value, mesh: usize) -> impl Iterator<Item = &Value> {
    root["meshes"][mesh]["primitives"].as_array().into_iter().flatten()
}

/// A number without the dust that sums leave behind its last digit.
fn clean(x: f64) -> f64 {
    format!("{x:.9e}").parse().unwrap_or(x)
}

/// The points of these meshes as whole numbers; returns the place of the number zero and the way to the next. `None`: they are
/// what they were, because so wide a thing needs more than two bytes for a point, or because its shapes move them.
fn points(p: &mut Parts, k: &Kin) -> Option<([f64; 3], f64)> {
    let meshes: BTreeSet<usize> = k.nodes.iter().filter_map(|n| Some(p.root["nodes"][*n]["mesh"].as_u64()? as usize)).collect();
    if meshes.iter().flat_map(|m| prims(&p.root, *m)).any(|a| a.get("targets").is_some()) {
        return None;
    }
    let of = |a: &Value| Some(a["attributes"]["POSITION"].as_u64()? as usize);
    let all: BTreeSet<usize> = meshes.iter().flat_map(|m| prims(&p.root, *m)).filter_map(of).collect();
    let mut got = vec![];
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for a in all {
        let (v, b, f) = floats(p, a)?;
        for at in f.as_chunks::<3>().0 {
            for c in 0..3 {
                lo[c] = lo[c].min(f64::from(at[c]));
                hi[c] = hi[c].max(f64::from(at[c]));
            }
        }
        got.push((a, v, b, f));
    }
    let step = step((0..3).map(|c| hi[c] - lo[c]).fold(0.0, f64::max));
    let zero = lo.map(|x| (x / step).floor());
    let fits = |c: usize| zero[c].is_finite() && (hi[c] / step).round() - zero[c] <= 65_535.0;
    if got.is_empty() || step * k.scale > FINE * 1.000_001 || !(0..3).all(fits) {
        return None;
    }
    for (a, v, b, f) in got {
        let (mut lo, mut hi) = ([u16::MAX; 3], [0u16; 3]);
        let mut bytes = Vec::with_capacity(f.len() / 3 * 8);
        for at in f.as_chunks::<3>().0 {
            for c in 0..3 {
                let q = ((f64::from(at[c]) / step).round() - zero[c]).clamp(0.0, 65_535.0) as u16;
                (lo[c], hi[c]) = (lo[c].min(q), hi[c].max(q));
                bytes.extend(q.to_le_bytes());
            }
            bytes.extend([0; 2]);
        }
        swap(p, a, (v, b), 5123, 8, bytes);
        p.root["accessors"][a]["min"] = json!(lo);
        p.root["accessors"][a]["max"] = json!(hi);
    }
    Some((zero.map(|x| clean(x * step)), step))
}

/// Does it show where a direction is off by half a degree? A mirror does, a wall does not.
fn shiny(m: &Value) -> bool {
    let r = &m["pbrMetallicRoughness"];
    let coat = ["KHR_materials_clearcoat", "KHR_materials_transmission"].iter().any(|e| m["extensions"].get(e).is_some());
    coat || r.get("metallicRoughnessTexture").is_some() || r["roughnessFactor"].as_f64().is_some_and(|x| x < 0.5)
}

/// Directions in one byte a number, or in two on what shines. Returns whether there were any.
fn ways(p: &mut Parts) -> bool {
    // an accessor, and whether it needs two bytes
    let mut all: BTreeMap<usize, bool> = BTreeMap::new();
    let mut turns: BTreeSet<usize> = BTreeSet::new();
    for a in p.root["meshes"].as_array().into_iter().flatten().filter_map(|m| m["primitives"].as_array()).flatten() {
        if a.get("targets").is_some() {
            continue;
        }
        let m = a["material"].as_u64().map_or(&Value::Null, |m| &p.root["materials"][m as usize]);
        if let Some(n) = a["attributes"]["NORMAL"].as_u64() {
            *all.entry(n as usize).or_default() |= shiny(m);
        }
        turns.extend(a["attributes"]["TANGENT"].as_u64().map(|t| t as usize));
    }
    let one = |x: &f32| (x.clamp(-1.0, 1.0) * 127.0).round() as i8;
    let mut done = false;
    for (a, fine) in all {
        let Some((v, b, f)) = floats(p, a) else { continue };
        let n = f.as_chunks::<3>().0;
        if fine {
            let two = |x: &f32| ((x.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes();
            let bytes = n.iter().flat_map(|n| n.iter().flat_map(two).chain([0; 2])).collect();
            swap(p, a, (v, b), 5122, 8, bytes);
        } else {
            let bytes = n.iter().flat_map(|n| n.iter().map(|x| one(x) as u8).chain([0])).collect();
            swap(p, a, (v, b), 5120, 4, bytes);
        }
        p.root["accessors"][a]["normalized"] = json!(true);
        done = true;
    }
    for a in turns {
        let Some((v, b, f)) = floats(p, a) else { continue };
        let bytes = f.iter().map(|x| one(x) as u8).collect();
        swap(p, a, (v, b), 5120, 4, bytes);
        p.root["accessors"][a]["normalized"] = json!(true);
        done = true;
    }
    done
}

/// Adds numbers to the file that no mesh reads; returns their accessor.
fn add(p: &mut Parts, kind: &str, wide: usize, f: &[f32]) -> usize {
    let bytes: Vec<u8> = f.iter().flat_map(|x| x.to_le_bytes()).collect();
    let mut push = |list: &str, v: Value| {
        let l = &mut p.root[list];
        if !l.is_array() {
            *l = json!([]);
        }
        let l = l.as_array_mut().expect("an array");
        l.push(v);
        l.len() - 1
    };
    let v = push("bufferViews", json!({"buffer": p.bufs.len(), "byteOffset": 0, "byteLength": bytes.len()}));
    let a = push("accessors", json!({"bufferView": v, "componentType": 5126, "count": f.len() / wide, "type": kind}));
    p.bufs.push(bytes);
    a
}

/// PNG pictures as WebP, which says the same in less; true when one was.
fn pictures(p: &mut Parts) -> bool {
    use rayon::prelude::*;
    let all: Vec<(usize, usize, usize)> = p.root["images"].as_array().into_iter().flatten().enumerate()
        .filter(|(_, i)| i["mimeType"] == "image/png")
        .filter_map(|(k, i)| {
            let v = i["bufferView"].as_u64()? as usize;
            Some((k, v, p.root["bufferViews"][v]["buffer"].as_u64()? as usize))
        })
        .collect();
    let new: Vec<(usize, usize, usize, Vec<u8>)> = all.into_par_iter()
        .filter_map(|(k, v, b)| {
            let i = image::load_from_memory_with_format(&p.bufs[b], image::ImageFormat::Png).ok()?;
            let (w, h) = (i.width(), i.height());
            let mut out = vec![];
            let e = image_webp::WebPEncoder::new(&mut out);
            // no other kind of picture is made here, and one of 16 bits would lose some
            match i {
                image::DynamicImage::ImageRgb8(i) => e.encode(&i, w, h, image_webp::ColorType::Rgb8),
                image::DynamicImage::ImageRgba8(i) => e.encode(&i, w, h, image_webp::ColorType::Rgba8),
                _ => return None,
            }
            .ok()?;
            (out.len() * 20 < p.bufs[b].len() * 19).then_some((k, v, b, out))
        })
        .collect();
    let done: BTreeSet<u64> = new.iter().map(|n| n.0 as u64).collect();
    for (k, v, b, out) in new {
        p.root["images"][k]["mimeType"] = json!("image/webp");
        p.root["bufferViews"][v]["byteLength"] = json!(out.len());
        p.bufs[b] = out;
    }
    for t in p.root.get_mut("textures").and_then(Value::as_array_mut).into_iter().flatten() {
        if t["source"].as_u64().is_some_and(|s| done.contains(&s)) {
            let s = t.as_object_mut().and_then(|t| t.remove("source"));
            t["extensions"][WEBP] = json!({"source": s});
        }
    }
    !done.is_empty()
}

/// Says that a reader has to know `what`.
fn need(p: &mut Parts, what: &str) {
    for list in ["extensionsUsed", "extensionsRequired"] {
        let l = &mut p.root[list];
        if !l.is_array() {
            *l = json!([]);
        }
        if let Some(l) = l.as_array_mut().filter(|l| l.iter().all(|x| x != what)) {
            l.push(json!(what));
        }
    }
}

/// Packs a finished file: `kin` says which meshes count in which steps, `many` which nodes stand at many places.
pub(crate) fn pack(p: &mut Parts, kin: &[Kin], many: &[Many]) {
    let listed: BTreeSet<usize> = many.iter().flat_map(|m| m.nodes.iter().copied()).collect();
    // for each node of a list: where its number zero is, and its step
    let mut from: BTreeMap<usize, ([f64; 3], f64)> = BTreeMap::new();
    let mut whole = false;
    for k in kin {
        let Some((zero, s)) = points(p, k) else { continue };
        whole = true;
        for n in &k.nodes {
            if listed.contains(n) {
                from.insert(*n, (zero, s));
                continue;
            }
            // the mesh goes to a node below, so that the one with the name keeps the place and size it has
            let node = &mut p.root["nodes"][*n];
            let Some(mesh) = node.as_object_mut().and_then(|n| n.remove("mesh")) else { continue };
            let name = node["name"].as_str().map_or("mesh".into(), |n| format!("{n}_mesh"));
            let below = json!({"name": name, "mesh": mesh, "translation": zero, "scale": [s, s, s]});
            let all = p.root["nodes"].as_array_mut().expect("the nodes of a scene");
            all.push(below);
            let i = all.len() - 1;
            let node = &mut p.root["nodes"][*n];
            if !node["children"].is_array() {
                node["children"] = json!([]);
            }
            node["children"].as_array_mut().expect("an array").push(json!(i));
        }
    }
    whole |= ways(p);
    for m in many {
        // meshes for far away count in the same steps from the same zero, so they share the places
        let (zero, step) = m.nodes.first().and_then(|n| from.get(n)).copied().unwrap_or(([0.0; 3], 1.0));
        let (mut at, mut turn, mut size) = (vec![], vec![], vec![]);
        for xf in &m.at {
            let (t, r, s) = conv::ir_to_trs(xf, false, false);
            let off = conv::rotate(r.map(f64::from), std::array::from_fn(|c| f64::from(s[c]) * zero[c]));
            at.extend((0..3).map(|c| (f64::from(t[c]) + off[c]) as f32));
            turn.extend(r);
            size.extend(s.map(|x| (f64::from(x) * step) as f32));
        }
        let mut of = serde_json::Map::new();
        of.insert("TRANSLATION".into(), json!(add(p, "VEC3", 3, &at)));
        if turn.as_chunks::<4>().0.iter().any(|q| *q != [0.0, 0.0, 0.0, 1.0]) {
            of.insert("ROTATION".into(), json!(add(p, "VEC4", 4, &turn)));
        }
        if size.iter().any(|s| *s != 1.0) {
            of.insert("SCALE".into(), json!(add(p, "VEC3", 3, &size)));
        }
        for n in &m.nodes {
            p.root["nodes"][*n]["extensions"][LISTS] = json!({"attributes": of});
        }
    }
    for (on, what) in [(whole, WHOLE), (!many.is_empty(), LISTS), (pictures(p), WEBP)] {
        if on {
            need(p, what);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_round_and_reach_far_enough() {
        for wide in [1e-3, 0.013, 0.5, 1.0, 2.1, 6.5534, 6.6, 12.0, 32.0, 32.767, 400.0] {
            let s = step(wide);
            assert!(s * 65_534.0 >= wide * (1.0 - 1e-12), "{wide}: {s}");
            assert!(s < wide / 65_534.0 * 2.6, "{wide}: {s}");
            let first = format!("{s:e}");
            assert!(["1", "2", "5"].contains(&first.split('e').next().unwrap()), "{wide}: {first}");
        }
        assert_eq!(step(32.0), 5e-4);
        assert_eq!(step(2.1), 5e-5);
    }
}

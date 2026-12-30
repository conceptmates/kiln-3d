//! Writes a GLB file: y up, as glTF wants it.
use crate::geo::V;
use serde_json::{json, Value};

#[derive(Default)]
pub struct Glb {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    meshes: Vec<Value>,
    nodes: Vec<Value>,
    materials: Vec<Value>,
    images: Vec<Value>,
    textures: Vec<Value>,
    skins: Vec<Value>,
    /// Nodes that hang on no other.
    roots: Vec<usize>,
}

/// The part of a mesh that has one material, in Kiln's axes.
#[derive(Default, Clone)]
pub struct Piece {
    pub v: Vec<V>,
    pub n: Vec<V>,
    pub uv: Vec<[f32; 2]>,
    pub colour: Vec<V>,
    pub f: Vec<[u32; 3]>,
    /// Joints of the skin and how much each moves the point.
    pub bind: Vec<[(u32, f32); 4]>,
}

impl Piece {
    /// Adds another piece of the same kind.
    pub fn join(&mut self, o: Piece) {
        let n = self.v.len() as u32;
        self.v.extend(o.v);
        self.n.extend(o.n);
        self.uv.extend(o.uv);
        self.colour.extend(o.colour);
        self.bind.extend(o.bind);
        self.f.extend(o.f.iter().map(|t| t.map(|i| i + n)));
    }
}

fn up(p: V) -> V {
    [p[0], p[2], -p[1]]
}

impl Glb {
    fn view(&mut self, b: &[u8], target: Option<u32>) -> usize {
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        let mut v = json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": b.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.bin.extend(b);
        self.views.push(v);
        self.views.len() - 1
    }
    fn list(&mut self, b: &[u8], n: usize, kind: &str, of: u32, target: Option<u32>) -> usize {
        let view = self.view(b, target);
        self.accessors.push(json!({"bufferView": view, "componentType": of, "count": n, "type": kind}));
        self.accessors.len() - 1
    }
    fn floats(&mut self, v: &[f32], n: usize, kind: &str, target: Option<u32>) -> usize {
        self.list(&v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>(), n, kind, 5126, target)
    }

    /// `linear`: base colour as light, not as a screen shows it. A name that is there already keeps what it is.
    pub fn material(&mut self, name: &str, linear: V, rough: f32) -> usize {
        if let Some(k) = self.materials.iter().position(|m| m["name"] == name) {
            return k;
        }
        self.materials.push(json!({"name": name, "pbrMetallicRoughness": {"baseColorFactor": [linear[0], linear[1], linear[2], 1.0], "roughnessFactor": rough, "metallicFactor": 0.0}, "doubleSided": true}));
        self.materials.len() - 1
    }

    /// Joints as nodes: name, the one it hangs on, place. All unturned.
    pub fn bones(&mut self, name: &str, list: &[(String, Option<usize>, V)]) {
        let first = self.nodes.len();
        for (n, on, p) in list {
            let from = on.map_or([0.0; 3], |o| list[o].2);
            let t = up(std::array::from_fn(|k| p[k] - from[k]));
            self.nodes.push(json!({"name": n, "translation": t}));
        }
        for (i, (_, on, _)) in list.iter().enumerate() {
            match on {
                Some(o) => {
                    let kids = &mut self.nodes[first + o]["children"];
                    if kids.is_null() {
                        *kids = json!([]);
                    }
                    kids.as_array_mut().expect("a list").push(json!(first + i));
                }
                None => self.roots.push(first + i),
            }
        }
        let inverse: Vec<f32> = list.iter().flat_map(|(_, _, p)| { let p = up(*p); [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -p[0], -p[1], -p[2], 1.0] }).collect();
        let a = self.floats(&inverse, list.len(), "MAT4", None);
        self.skins.push(json!({"name": name, "inverseBindMatrices": a, "joints": (first..first + list.len()).collect::<Vec<_>>()}));
    }

    /// A mesh of several pieces, each with its material, on the joints of [`Glb::bones`] when it goes with them.
    pub fn mesh(&mut self, name: &str, pieces: &[(Piece, usize)]) {
        let list: Vec<Value> = pieces.iter().map(|(p, material)| self.piece(p, Some(*material))).collect();
        self.meshes.push(json!({"name": name, "primitives": list}));
        let mut node = json!({"name": name, "mesh": self.meshes.len() - 1});
        if pieces.iter().any(|p| !p.0.bind.is_empty()) {
            node["skin"] = json!(0);
        }
        self.roots.push(self.nodes.len());
        self.nodes.push(node);
    }

    /// A mesh in the file that no node draws: what clothes are simulated with ([`crate::wear::Garment::sim`]). `cut`: the way from
    /// each of its points to where it lay before it hung.
    pub fn aside(&mut self, name: &str, p: &Piece, cut: &[V]) {
        let mut piece = self.piece(p, None);
        if !cut.is_empty() {
            piece["targets"] = json!([{"POSITION": self.places(cut)}]);
        }
        self.meshes.push(json!({"name": name, "primitives": [piece]}));
    }

    /// Points, with the box they lie in.
    fn places(&mut self, v: &[V]) -> usize {
        let v: Vec<V> = v.iter().map(|p| up(*p)).collect();
        let place = self.floats(v.as_flattened(), v.len(), "VEC3", Some(34962));
        let end = |f: fn(f32, f32) -> f32, s: f32| v.iter().fold([s; 3], |a, p| std::array::from_fn(|k| f(a[k], p[k])));
        self.accessors[place]["min"] = json!(end(f32::min, f32::MAX));
        self.accessors[place]["max"] = json!(end(f32::max, f32::MIN));
        place
    }

    /// Without a material it has no normals.
    fn piece(&mut self, p: &Piece, material: Option<usize>) -> Value {
        const POINTS: Option<u32> = Some(34962);
        let v = &p.v;
        let mut at = json!({"POSITION": self.places(v)});
        if material.is_some() {
            let n: Vec<V> = if p.n.len() == v.len() { p.n.clone() } else { crate::geo::normals(v, &p.f) };
            let n: Vec<V> = n.iter().map(|p| up(*p)).collect();
            at["NORMAL"] = json!(self.floats(n.as_flattened(), n.len(), "VEC3", POINTS));
        }
        if !p.uv.is_empty() {
            at["TEXCOORD_0"] = json!(self.floats(p.uv.as_flattened(), v.len(), "VEC2", POINTS));
        }
        if !p.colour.is_empty() {
            at["COLOR_0"] = json!(self.floats(p.colour.as_flattened(), v.len(), "VEC3", POINTS));
        }
        if !p.bind.is_empty() {
            let j: Vec<u8> = p.bind.iter().flatten().map(|b| b.0 as u8).collect();
            // shares of 65535 that add up to it
            let w: Vec<u8> = p.bind.iter().flat_map(|b| { let mut w = b.map(|b| (b.1 * 65535.0).round() as i32); w[0] += 65535 - w.iter().sum::<i32>(); w }).flat_map(|w| (w as u16).to_le_bytes()).collect();
            at["JOINTS_0"] = json!(self.list(&j, v.len(), "VEC4", 5121, POINTS));
            let w = self.list(&w, v.len(), "VEC4", 5123, POINTS);
            self.accessors[w]["normalized"] = json!(true);
            at["WEIGHTS_0"] = json!(w);
        }
        let idx: Vec<u8> = p.f.iter().flatten().flat_map(|i| i.to_le_bytes()).collect();
        let faces = self.list(&idx, p.f.len() * 3, "SCALAR", 5125, Some(34963));
        let mut out = json!({"attributes": at, "indices": faces});
        if let Some(m) = material {
            out["material"] = json!(m);
        }
        out
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        let mut doc = json!({
            "asset": {"version": "2.0", "generator": "kiln-people"}, "scene": 0, "scenes": [{"nodes": self.roots}], "nodes": self.nodes, "meshes": self.meshes,
            "materials": self.materials, "accessors": self.accessors, "bufferViews": self.views, "buffers": [{"byteLength": self.bin.len()}],
        });
        for (k, v) in [("skins", self.skins), ("images", self.images), ("textures", self.textures)] {
            if !v.is_empty() {
                doc[k] = json!(v);
            }
        }
        let mut t = doc.to_string().into_bytes();
        t.resize(t.len().next_multiple_of(4), b' ');
        let mut out = b"glTF".to_vec();
        for v in [2, (28 + t.len() + self.bin.len()) as u32, t.len() as u32, 0x4E4F_534A] {
            out.extend(v.to_le_bytes());
        }
        out.extend(t);
        for v in [self.bin.len() as u32, 0x004E_4942] {
            out.extend(v.to_le_bytes());
        }
        out.extend(self.bin);
        out
    }
}

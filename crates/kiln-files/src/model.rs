//! What every reader makes, and the `.glb` it becomes. Space: glTF's, metres, Y up, right-handed.
use serde_json::{json, Value};

pub type V3 = [f32; 3];
pub type Quat = [f32; 4];

/// A node of the tree. `r` is x, y, z, w.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    pub parent: Option<usize>,
    pub t: V3,
    pub r: Quat,
    pub s: V3,
    pub mesh: Option<usize>,
    pub skin: Option<usize>,
}

impl Node {
    pub fn new(name: impl Into<String>) -> Node {
        Node {
            name: name.into(),
            parent: None,
            t: [0.0; 3],
            r: [0.0, 0.0, 0.0, 1.0],
            s: [1.0; 3],
            mesh: None,
            skin: None,
        }
    }
}

/// Triangles of one material. Every array but `idx` and those of the shape keys is empty or as long as `pos`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prim {
    pub pos: Vec<V3>,
    pub nor: Vec<V3>,
    pub uv: Vec<[f32; 2]>,
    /// Linear RGBA.
    pub col: Vec<[f32; 4]>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub idx: Vec<u32>,
    /// Offsets of each shape key of the mesh, and what each adds to the normals (or none of them does).
    pub targets: Vec<Vec<V3>>,
    pub target_nor: Vec<Vec<V3>>,
    pub mat: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub name: String,
    pub prims: Vec<Prim>,
    /// Shape keys: name and value at rest.
    pub targets: Vec<(String, f32)>,
}

/// Textures are indices into [`Model::images`]. Colours are linear.
#[derive(Clone, Debug, PartialEq)]
pub struct Mat {
    pub name: String,
    pub base: [f32; 4],
    pub metal: f32,
    pub rough: f32,
    pub emit: V3,
    pub base_tex: Option<usize>,
    pub normal_tex: Option<usize>,
    /// Roughness in green, metalness in blue.
    pub mr_tex: Option<usize>,
    pub emit_tex: Option<usize>,
    /// The base texture has holes in its alpha channel.
    pub cut: bool,
}

impl Mat {
    pub fn new(name: impl Into<String>) -> Mat {
        Mat {
            name: name.into(),
            base: [0.8, 0.8, 0.8, 1.0],
            metal: 0.0,
            rough: 0.5,
            emit: [0.0; 3],
            base_tex: None,
            normal_tex: None,
            mr_tex: None,
            emit_tex: None,
            cut: false,
        }
    }
}

/// A PNG, JPEG or WebP file.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub name: String,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Bones of a skinned mesh. `ibm`: mesh space to bone space, column by column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skin {
    pub name: String,
    pub joints: Vec<usize>,
    pub ibm: Vec<[f32; 16]>,
}

/// Keys of one node, times in seconds.
#[derive(Clone, Debug, PartialEq)]
pub enum Keys {
    Move(Vec<(f32, V3)>),
    Turn(Vec<(f32, Quat)>),
    Scale(Vec<(f32, V3)>),
    /// One value per shape key.
    Shape(Vec<(f32, Vec<f32>)>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Clip {
    pub name: String,
    pub tracks: Vec<(usize, Keys)>,
}

/// A file, read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub nodes: Vec<Node>,
    pub meshes: Vec<Mesh>,
    pub mats: Vec<Mat>,
    pub images: Vec<Image>,
    pub skins: Vec<Skin>,
    pub clips: Vec<Clip>,
    /// The Gaussian splats mesh 0 stands for (see [`crate::splat`]).
    pub splats: Option<crate::splat::Splats>,
    /// What was left out or guessed, for the user.
    pub notes: Vec<String>,
}

/// The binary chunk of a `.glb` while it is filled.
#[derive(Default)]
struct Bin {
    data: Vec<u8>,
    views: Vec<Value>,
    accs: Vec<Value>,
}

impl Bin {
    fn view(&mut self, b: &[u8], target: Option<u32>) -> usize {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        let mut v = json!({"buffer": 0, "byteOffset": self.data.len(), "byteLength": b.len()});
        if let Some(t) = target {
            v["target"] = t.into();
        }
        self.data.extend_from_slice(b);
        self.views.push(v);
        self.views.len() - 1
    }

    fn acc(&mut self, view: usize, comp: u32, n: usize, ty: &str) -> usize {
        self.accs.push(json!({"bufferView": view, "componentType": comp, "count": n, "type": ty}));
        self.accs.len() - 1
    }

    fn floats<const N: usize>(&mut self, v: &[[f32; N]], target: Option<u32>, bounds: bool) -> usize {
        let b: Vec<u8> = v.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
        let w = self.view(&b, target);
        let ty = ["SCALAR", "VEC2", "VEC3", "VEC4"].get(N - 1).unwrap_or(&"MAT4");
        let a = self.acc(w, 5126, v.len(), ty);
        if bounds {
            self.bounds(a, v);
        }
        a
    }

    fn bounds<const N: usize>(&mut self, a: usize, v: &[[f32; N]]) {
        if v.is_empty() {
            return;
        }
        let fold = |f: fn(f32, f32) -> f32, s| v.iter().fold([s; N], |a, x| std::array::from_fn(|i| f(a[i], x[i]))).to_vec();
        self.accs[a]["min"] = json!(fold(f32::min, f32::INFINITY));
        self.accs[a]["max"] = json!(fold(f32::max, f32::NEG_INFINITY));
    }

    /// The offsets of a shape key: only the points that move, where that takes less.
    fn moves(&mut self, v: &[V3]) -> usize {
        let mut on: Vec<u32> = (0..v.len() as u32).filter(|i| v[*i as usize] != [0.0; 3]).collect();
        if v.is_empty() || on.len() * 4 >= v.len() * 3 {
            return self.floats(v, VERTS, true);
        }
        if on.is_empty() {
            // an empty list is not allowed
            on.push(0);
        }
        let at: Vec<u8> = on.iter().flat_map(|i| i.to_le_bytes()).collect();
        let by: Vec<u8> = on.iter().flat_map(|i| v[*i as usize]).flat_map(f32::to_le_bytes).collect();
        let (at, by) = (self.view(&at, None), self.view(&by, None));
        self.accs.push(json!({"componentType": 5126, "count": v.len(), "type": "VEC3", "sparse": {"count": on.len(),
            "indices": {"bufferView": at, "componentType": 5125}, "values": {"bufferView": by}}}));
        self.bounds(self.accs.len() - 1, v);
        self.accs.len() - 1
    }
}

const VERTS: Option<u32> = Some(34962);
const INDEX: Option<u32> = Some(34963);

impl Model {
    /// Triangles of all meshes.
    pub fn triangles(&self) -> usize {
        self.meshes.iter().flat_map(|m| &m.prims).map(|p| p.idx.len() / 3).sum()
    }

    /// World matrix of node `i`, row by row.
    pub fn world(&self, i: usize) -> [[f64; 4]; 4] {
        let n = &self.nodes[i];
        let m = trs(n.t.map(f64::from), n.r.map(f64::from), n.s.map(f64::from));
        match n.parent {
            Some(p) if p != i => mul(&self.world(p), &m),
            _ => m,
        }
    }

    /// Everything in one binary glTF file.
    pub fn glb(&self) -> Vec<u8> {
        let mut b = Bin::default();
        let mut meshes: Vec<Value> = self.meshes.iter().map(|m| mesh(&mut b, m)).collect();
        if let (Some(s), Some(m)) = (&self.splats, meshes.first_mut()) {
            let view = b.view(s.bytes(), None);
            m["extras"] = json!({"kiln_splats": {"view": view, "degree": s.degree, "count": s.len()}});
        }
        let images: Vec<Value> = self
            .images
            .iter()
            .map(|i| json!({"name": i.name, "mimeType": i.mime, "bufferView": b.view(&i.bytes, None)}))
            .collect();
        let skins: Vec<Value> = self
            .skins
            .iter()
            .map(|s| json!({"name": s.name, "joints": s.joints, "inverseBindMatrices": b.floats(&s.ibm, None, false)}))
            .collect();
        let clips: Vec<Value> = self.clips.iter().filter_map(|c| clip(&mut b, c)).collect();
        let nodes: Vec<Value> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let mut v = json!({"name": n.name, "translation": n.t, "rotation": n.r, "scale": n.s});
                let kids: Vec<usize> = (0..self.nodes.len()).filter(|k| self.nodes[*k].parent == Some(i)).collect();
                for (k, x) in [("mesh", n.mesh), ("skin", n.skin)] {
                    if let Some(x) = x {
                        v[k] = x.into();
                    }
                }
                if !kids.is_empty() {
                    v["children"] = json!(kids);
                }
                v
            })
            .collect();
        let roots: Vec<usize> = (0..self.nodes.len()).filter(|i| self.nodes[*i].parent.is_none()).collect();
        let textures: Vec<Value> = (0..self.images.len()).map(|i| json!({"source": i, "sampler": 0})).collect();
        let mut j = json!({
            "asset": {"version": "2.0", "generator": "kiln-files"},
            "scene": 0,
            "scenes": [{"nodes": roots}],
        });
        for (k, v) in [
            ("nodes", nodes),
            ("meshes", meshes),
            ("materials", self.mats.iter().map(material).collect()),
            ("images", images),
            ("textures", textures),
            ("skins", skins),
            ("animations", clips),
        ] {
            if !v.is_empty() {
                j[k] = v.into();
            }
        }
        if !self.images.is_empty() {
            j["samplers"] = json!([{"wrapS": 10497, "wrapT": 10497}]);
        }
        b.data.resize(b.data.len().next_multiple_of(4), 0);
        if !b.data.is_empty() {
            j["bufferViews"] = b.views.into();
            j["accessors"] = b.accs.into();
            j["buffers"] = json!([{"byteLength": b.data.len()}]);
        }
        let mut text = j.to_string().into_bytes();
        text.resize(text.len().next_multiple_of(4), b' ');
        let mut out = b"glTF".to_vec();
        let total = 12 + 8 + text.len() + if b.data.is_empty() { 0 } else { 8 + b.data.len() };
        for x in [2, total as u32, text.len() as u32, 0x4E4F_534A] {
            out.extend(x.to_le_bytes());
        }
        out.extend(text);
        if !b.data.is_empty() {
            out.extend((b.data.len() as u32).to_le_bytes());
            out.extend(0x004E_4942u32.to_le_bytes());
            out.extend(b.data);
        }
        out
    }
}

fn mesh(b: &mut Bin, m: &Mesh) -> Value {
    let prims: Vec<Value> = m
        .prims
        .iter()
        .map(|p| {
            let mut a = json!({"POSITION": b.floats(&p.pos, VERTS, true)});
            if !p.nor.is_empty() {
                a["NORMAL"] = b.floats(&p.nor, VERTS, false).into();
            }
            if !p.uv.is_empty() {
                a["TEXCOORD_0"] = b.floats(&p.uv, VERTS, false).into();
            }
            if !p.col.is_empty() {
                a["COLOR_0"] = b.floats(&p.col, VERTS, false).into();
            }
            if !p.joints.is_empty() {
                let raw: Vec<u8> = p.joints.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
                let v = b.view(&raw, VERTS);
                a["JOINTS_0"] = b.acc(v, 5123, p.joints.len(), "VEC4").into();
                a["WEIGHTS_0"] = b.floats(&p.weights, VERTS, false).into();
            }
            let raw: Vec<u8> = p.idx.iter().flat_map(|x| x.to_le_bytes()).collect();
            let v = b.view(&raw, INDEX);
            let mut o = json!({"attributes": a, "indices": b.acc(v, 5125, p.idx.len(), "SCALAR")});
            if let Some(x) = p.mat {
                o["material"] = x.into();
            }
            if !p.targets.is_empty() {
                o["targets"] = p.targets.iter().enumerate().map(|(i, t)| match p.target_nor.get(i) {
                    Some(n) => json!({"POSITION": b.moves(t), "NORMAL": b.moves(n)}),
                    None => json!({"POSITION": b.moves(t)}),
                }).collect();
            }
            o
        })
        .collect();
    let mut v = json!({"name": m.name, "primitives": prims});
    if !m.targets.is_empty() {
        v["weights"] = m.targets.iter().map(|t| t.1).collect();
        v["extras"] = json!({"targetNames": m.targets.iter().map(|t| &t.0).collect::<Vec<_>>()});
    }
    v
}

fn material(m: &Mat) -> Value {
    let mut p = json!({"baseColorFactor": m.base, "metallicFactor": m.metal, "roughnessFactor": m.rough});
    let tex = |t: Option<usize>| t.map(|i| json!({"index": i}));
    if let Some(t) = tex(m.base_tex) {
        p["baseColorTexture"] = t;
    }
    if let Some(t) = tex(m.mr_tex) {
        p["metallicRoughnessTexture"] = t;
    }
    let mut v = json!({"name": m.name, "pbrMetallicRoughness": p, "doubleSided": true});
    if let Some(t) = tex(m.normal_tex) {
        v["normalTexture"] = t;
    }
    if let Some(t) = tex(m.emit_tex) {
        v["emissiveTexture"] = t;
    }
    let top = m.emit.iter().copied().fold(0.0, f32::max);
    if top > 0.0 {
        v["emissiveFactor"] = json!(m.emit.map(|e| e / top.max(1.0)));
        if top > 1.0 {
            v["extensions"] = json!({"KHR_materials_emissive_strength": {"emissiveStrength": top}});
        }
    }
    if m.cut {
        v["alphaMode"] = "MASK".into();
    } else if m.base[3] < 1.0 {
        v["alphaMode"] = "BLEND".into();
    }
    v
}

fn clip(b: &mut Bin, c: &Clip) -> Option<Value> {
    let (mut samplers, mut channels) = (vec![], vec![]);
    for (node, k) in &c.tracks {
        let mut put = |path: &str, times: Vec<[f32; 1]>, out: usize, b: &mut Bin| {
            let input = b.floats(&times, None, true);
            channels.push(json!({"sampler": samplers.len(), "target": {"node": node, "path": path}}));
            samplers.push(json!({"input": input, "output": out, "interpolation": "LINEAR"}));
        };
        match k {
            Keys::Move(v) | Keys::Scale(v) if !v.is_empty() => {
                let o = b.floats(&v.iter().map(|k| k.1).collect::<Vec<_>>(), None, false);
                let path = if matches!(k, Keys::Move(_)) { "translation" } else { "scale" };
                put(path, v.iter().map(|k| [k.0]).collect(), o, b);
            }
            Keys::Turn(v) if !v.is_empty() => {
                let o = b.floats(&v.iter().map(|k| k.1).collect::<Vec<_>>(), None, false);
                put("rotation", v.iter().map(|k| [k.0]).collect(), o, b);
            }
            Keys::Shape(v) if !v.is_empty() => {
                let f: Vec<[f32; 1]> = v.iter().flat_map(|k| k.1.iter().map(|x| [*x])).collect();
                let o = b.floats(&f, None, false);
                put("weights", v.iter().map(|k| [k.0]).collect(), o, b);
            }
            _ => {}
        }
    }
    (!channels.is_empty()).then(|| json!({"name": c.name, "samplers": samplers, "channels": channels}))
}

/// `translate * rotate * scale`, row by row.
pub fn trs(t: [f64; 3], q: [f64; 4], s: [f64; 3]) -> [[f64; 4]; 4] {
    let r = mat3(q);
    let row = |i: usize| [r[i][0] * s[0], r[i][1] * s[1], r[i][2] * s[2], t[i]];
    [row(0), row(1), row(2), [0.0, 0.0, 0.0, 1.0]]
}

/// Rotation matrix of a quaternion x, y, z, w.
pub fn mat3([x, y, z, w]: [f64; 4]) -> [[f64; 3]; 3] {
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// Matrix product.
pub fn mul(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..4).map(|k| a[i][k] * b[k][j]).sum()))
}

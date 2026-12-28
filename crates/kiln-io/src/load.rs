//! On-demand loading of referenced asset data into IR space (Z-up): mesh arrays, animation tracks,
//! inverse bind matrices. Used by the renderer and by export.
use crate::conv;
use crate::glb::{frag_for, resolve, Asset, Assets, Frag};
use crate::Error;
use gltf::Semantic;
use kiln_ir::math::Mat4;
use kiln_ir::*;

fn asset_and<'a>(assets: &'a mut Assets, r: &AssetRef) -> Result<(&'a Asset, Frag), Error> {
    let a = assets.get(&r.file)?;
    let f = resolve(&a.doc, &r.frag)?;
    Ok((a, f))
}

/// Local bounds `[min, max]` (Z-up) of a mesh reference from the POSITION accessors' min/max:
/// no vertex data is read. `None` when the accessors carry no bounds.
///
/// ```no_run
/// let mut a = kiln_io::glb::Assets::new(".");
/// let b = kiln_io::load::mesh_bounds(&mut a, &kiln_ir::AssetRef::parse("scene.glb#Cube")).unwrap();
/// println!("{b:?}");
/// ```
pub fn mesh_bounds(assets: &mut Assets, r: &AssetRef) -> Result<Option<[[f32; 3]; 2]>, Error> {
    let (a, f) = asset_and(assets, r)?;
    let mesh = match f {
        Frag::Node(i) => a.doc.nodes().nth(i).and_then(|n| n.mesh()),
        Frag::Mesh(i) => a.doc.meshes().nth(i),
        _ => None,
    };
    let mesh = mesh.ok_or_else(|| Error::Ref(format!("{}#{} is not a mesh", r.file, r.frag)))?;
    let mut out: Option<[[f32; 3]; 2]> = None;
    for p in mesh.primitives() {
        let mut bb = p.bounding_box();
        // the file gives the numbers as it stores them
        let one = p.get(&Semantic::Positions).map_or(1.0, |x| a.whole(&x));
        for v in bb.min.iter_mut().chain(&mut bb.max) {
            *v /= one;
        }
        for corner in 0..8 {
            let g = [
                if corner & 1 == 0 {
                    bb.min[0]
                } else {
                    bb.max[0]
                },
                if corner & 2 == 0 {
                    bb.min[1]
                } else {
                    bb.max[1]
                },
                if corner & 4 == 0 {
                    bb.min[2]
                } else {
                    bb.max[2]
                },
            ];
            if g.iter().any(|v| !v.is_finite()) {
                continue;
            }
            let v = conv::pos_g2b(g);
            let o = out.get_or_insert([v, v]);
            for k in 0..3 {
                o[0][k] = o[0][k].min(v[k]);
                o[1][k] = o[1][k].max(v[k]);
            }
        }
    }
    Ok(out)
}

/// The Gaussian splats a mesh of a `.glb` stands for: its own triangles are only the box around them
/// ([`kiln_files::splat`]). `None` for any other mesh.
pub fn splats(assets: &mut Assets, r: &AssetRef) -> Result<Option<kiln_files::splat::Splats>, Error> {
    let Some(s) = splat_info(assets, r)? else { return Ok(None) };
    let a = assets.get(&r.file)?;
    let view = s["view"].as_u64().and_then(|i| a.doc.views().nth(i as usize));
    let bytes = view.and_then(|v| a.buffers.get(v.buffer().index())?.get(v.offset()..v.offset() + v.length()));
    let read = bytes.and_then(|b| kiln_files::splat::Splats::packed(s["degree"].as_u64()? as u32, b));
    read.map(Some).ok_or_else(|| Error::Ref(format!("{}: its Gaussian splats are damaged; import the scan again", r.file)))
}

/// What the mesh says about its splats (`view`, `degree`, `count`), when it stands for some.
pub fn splat_info(assets: &mut Assets, r: &AssetRef) -> Result<Option<serde_json::Value>, Error> {
    let (a, f) = asset_and(assets, r)?;
    let mesh = match f {
        Frag::Node(i) => a.doc.nodes().nth(i).and_then(|n| n.mesh()),
        Frag::Mesh(i) => a.doc.meshes().nth(i),
        _ => None,
    };
    let Some(x) = mesh.and_then(|m| m.extras().as_ref().map(|x| x.get().to_string())).filter(|x| x.contains("kiln_splats"))
    else {
        return Ok(None);
    };
    let x: serde_json::Value = serde_json::from_str(&x).unwrap_or_default();
    Ok(x.get("kiln_splats").cloned())
}

/// Triangles of a referenced mesh as its file states them, without reading one; `None` where only its data can tell (strips, fans).
///
/// ```
/// let r = kiln_ir::AssetRef::parse("no.glb#Cube");
/// assert!(kiln_io::load::mesh_tris(&mut kiln_io::glb::Assets::new("."), &r).is_err());
/// ```
pub fn mesh_tris(assets: &mut Assets, r: &AssetRef) -> Result<Option<usize>, Error> {
    let (a, f) = asset_and(assets, r)?;
    let mesh = match f {
        Frag::Node(i) => a.doc.nodes().nth(i).and_then(|n| n.mesh()),
        Frag::Mesh(i) => a.doc.meshes().nth(i),
        _ => None,
    };
    let one = |p: gltf::Primitive| {
        let all = p.indices().or_else(|| p.get(&gltf::Semantic::Positions)).map_or(0, |a| a.count());
        (p.mode() == gltf::mesh::Mode::Triangles).then_some(all / 3)
    };
    Ok(mesh.and_then(|m| m.primitives().map(one).sum()))
}

/// Mesh data of a reference (`file#Node` = that node's mesh, or `file#mesh:Name`), converted to Z-up.
///
/// ```no_run
/// let mut a = kiln_io::glb::Assets::new(".");
/// let m = kiln_io::load::mesh_data(&mut a, &kiln_ir::AssetRef::parse("scene.glb#Cube")).unwrap();
/// println!("{} primitives", m.prims.len());
/// ```
pub fn mesh_data(assets: &mut Assets, r: &AssetRef) -> Result<MeshData, Error> {
    mesh_in(assets.get(&r.file)?, r, true)
}

/// [`mesh_data`] of an asset that is loaded, only what gives its shape: positions, triangles, joints and weights.
pub fn mesh_shape(a: &Asset, r: &AssetRef) -> Result<MeshData, Error> {
    mesh_in(a, r, false)
}

/// Bytes of the shapes a mesh changes between, once they are loaded; it only counts, no number is read.
pub(crate) fn shape_bytes(a: &Asset, r: &AssetRef) -> usize {
    let mesh = match resolve(&a.doc, &r.frag) {
        Ok(Frag::Node(i)) => a.doc.nodes().nth(i).and_then(|n| n.mesh()),
        Ok(Frag::Mesh(i)) => a.doc.meshes().nth(i),
        _ => None,
    };
    let bytes = |x: Option<gltf::Accessor>| x.map_or(0, |x| x.count() * 12);
    let shapes = mesh.iter().flat_map(|m| m.primitives()).flat_map(|p| p.morph_targets());
    shapes.map(|t| bytes(t.positions()) + bytes(t.normals())).sum()
}

fn mesh_in(a: &Asset, r: &AssetRef, all: bool) -> Result<MeshData, Error> {
    let mesh = match resolve(&a.doc, &r.frag)? {
        Frag::Node(i) => a.doc.nodes().nth(i).and_then(|n| n.mesh()),
        Frag::Mesh(i) => a.doc.meshes().nth(i),
        _ => None,
    };
    let mesh = mesh.ok_or_else(|| Error::Ref(format!("{}#{} is not a mesh", r.file, r.frag)))?;
    let mut out = MeshData::default();
    for p in mesh.primitives() {
        let rd = p.reader(|b| a.buffers.get(b.index()).map(|v| v.as_slice()));
        let mut pd = PrimData {
            mode: p.mode().as_gl_enum(),
            ..Default::default()
        };
        pd.positions = a.numbers(p.get(&Semantic::Positions), conv::pos_g2b);
        pd.joints = rd
            .read_joints(0)
            .map(|it| it.into_u16().collect())
            .unwrap_or_default();
        pd.weights = rd
            .read_weights(0)
            .map(|it| it.into_f32().collect())
            .unwrap_or_default();
        pd.indices = rd
            .read_indices()
            .map(|it| it.into_u32().collect())
            .unwrap_or_default();
        if !all {
            out.prims.push(pd);
            continue;
        }
        pd.normals = a.numbers(p.get(&Semantic::Normals), conv::pos_g2b);
        pd.tangents = a.numbers(p.get(&Semantic::Tangents), |t: [f32; 4]| {
            let v = conv::pos_g2b([t[0], t[1], t[2]]);
            [v[0], v[1], v[2], t[3]]
        });
        let uv = |set| p.get(&Semantic::TexCoords(set));
        pd.uv0 = a.numbers(uv(0), |v| v);
        pd.uv1 = a.numbers(uv(1), |v| v);
        pd.uv_extra = (2..).map_while(uv).map(|x| a.numbers(Some(x), |v| v)).collect();
        pd.colors = rd
            .read_colors(0)
            .map(|it| it.into_rgba_f32().collect())
            .unwrap_or_default();
        for (sem, acc) in p.attributes() {
            use gltf::accessor::{DataType, Dimensions, Iter};
            let buf = |b: gltf::Buffer| a.buffers.get(b.index()).map(|v| v.as_slice());
            let kind = (acc.data_type(), acc.dimensions());
            match sem.to_string().as_str() {
                "_PIVOT" if kind == (DataType::F32, Dimensions::Vec3) => {
                    let it = Iter::<[f32; 3]>::new(acc, buf);
                    pd.pivot = it.map_or(vec![], |i| i.map(conv::pos_g2b).collect());
                }
                "_SWAY" if kind == (DataType::U8, Dimensions::Vec4) => {
                    pd.sway = Iter::new(acc, buf).map_or(vec![], |i| i.collect());
                }
                _ => {}
            }
        }
        for t in p.morph_targets() {
            pd.targets.push(MorphData {
                positions: a.numbers(t.positions(), conv::pos_g2b),
                normals: a.numbers(t.normals(), conv::pos_g2b),
                tangents: a.numbers(t.tangents(), conv::pos_g2b),
            });
        }
        out.prims.push(pd);
    }
    Ok(out)
}

/// Triangles without normals get flat faces, as glTF wants it: three corners of its own for every one.
pub(crate) fn flat(p: &mut PrimData) {
    let n = p.positions.len();
    let mut from = std::mem::take(&mut p.indices);
    if from.is_empty() {
        from = (0..n as u32).collect();
    }
    let there = |t: &&[u32; 3]| t.iter().all(|i| (*i as usize) < n);
    let from: Vec<u32> = from.as_chunks::<3>().0.iter().filter(there).flatten().copied().collect();
    fn at<T: Copy>(v: &mut Vec<T>, from: &[u32], n: usize) {
        *v = if v.len() == n { from.iter().map(|i| v[*i as usize]).collect() } else { vec![] };
    }
    at(&mut p.positions, &from, n);
    at(&mut p.uv0, &from, n);
    at(&mut p.uv1, &from, n);
    p.uv_extra.iter_mut().for_each(|u| at(u, &from, n));
    at(&mut p.colors, &from, n);
    at(&mut p.pivot, &from, n);
    at(&mut p.sway, &from, n);
    at(&mut p.joints, &from, n);
    at(&mut p.weights, &from, n);
    for t in &mut p.targets {
        at(&mut t.positions, &from, n);
        (t.normals, t.tangents) = (vec![], vec![]);
    }
    let way = |t: &[[f32; 3]; 3]| {
        let [a, b] = [1, 2].map(|i| [0, 1, 2].map(|k| f64::from(t[i][k]) - f64::from(t[0][k])));
        let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let l = c.iter().map(|x| x * x).sum::<f64>().sqrt();
        [if l > 1e-30 { c.map(|x| (x / l) as f32) } else { [0.0, 0.0, 1.0] }; 3]
    };
    p.normals = p.positions.as_chunks::<3>().0.iter().flat_map(way).collect();
    p.tangents = vec![];
    p.indices = (0..from.len() as u32).collect();
}

fn is_cl(o: &Object) -> bool {
    matches!(o.kind, ObjKind::Camera(_) | ObjKind::Light(_))
}

/// All tracks of a clip: the referenced glTF animation (converted to Z-up, times in frames) followed
/// by the clip's inline tracks. Channels whose target object is missing are skipped (count returned).
///
/// ```no_run
/// let s = kiln_ir::Scene::new("x");
/// let mut a = kiln_io::glb::Assets::new(".");
/// for c in &s.clips {
///     let (tracks, skipped) = kiln_io::load::clip_tracks(&s, c, &mut a).unwrap();
/// }
/// ```
pub fn clip_tracks(
    s: &Scene,
    clip: &Clip,
    assets: &mut Assets,
) -> Result<(Vec<Track>, usize), Error> {
    let mut out = Vec::new();
    let mut skipped = 0;
    // inline tracks (any clip) replace file channels of the same object and group (`key` edits)
    let inline: std::collections::HashSet<(Id, Prop)> = s
        .clips
        .iter()
        .flat_map(|c| c.tracks.iter().map(|t| (t.target, t.prop.group())))
        .collect();
    if let Some(r) = &clip.src {
        let (a, f) = asset_and(assets, r)?;
        let Frag::Anim(ai) = f else {
            return Err(Error::Ref(format!(
                "{}#{} is not an animation",
                r.file, r.frag
            )));
        };
        let anim = a.doc.animations().nth(ai).unwrap();
        let node_names: Vec<Option<&str>> = a.doc.nodes().map(|n| n.name()).collect();
        let fps = s.timeline.fps;
        let idx = s.index();
        for ch in anim.channels() {
            let key = frag_for("", ch.target().node().index(), &node_names);
            let id = clip
                .bind
                .iter()
                .find(|b| b.0 == key)
                .map(|b| b.1)
                .or_else(|| idx.find(Kind::Object, &key));
            let Some(o) = id.and_then(|id| s.object(id)) else {
                skipped += 1;
                continue;
            };
            let cl = is_cl(o);
            let pcl = o.parent.and_then(|p| s.object(p)).is_some_and(is_cl);
            let rd = ch.reader(|b| a.buffers.get(b.index()).map(|v| v.as_slice()));
            let times: Vec<f32> = rd
                .read_inputs()
                .map(|it| it.map(|t| t * fps).collect())
                .unwrap_or_default();
            let interp = match ch.sampler().interpolation() {
                gltf::animation::Interpolation::Step => Interp::Step,
                gltf::animation::Interpolation::Linear => Interp::Linear,
                gltf::animation::Interpolation::CubicSpline => Interp::Cubic,
            };
            use gltf::animation::util::ReadOutputs as R;
            let (prop, values): (Prop, Vec<f32>) = match rd.read_outputs() {
                Some(R::Translations(it)) => (
                    Prop::Pos,
                    it.flat_map(|v| conv::pos_node_g2b(v, pcl)).collect(),
                ),
                Some(R::Rotations(it)) => (
                    Prop::Quat,
                    it.into_f32()
                        .flat_map(|q| {
                            conv::quat_node_g2b(q.map(|x| x as f64), cl, pcl).map(|x| x as f32)
                        })
                        .collect(),
                ),
                Some(R::Scales(it)) => (Prop::Scale, it.flat_map(conv::scale_swap).collect()),
                Some(R::MorphTargetWeights(it)) => (Prop::Morph, it.into_f32().collect()),
                None => {
                    skipped += 1;
                    continue;
                }
            };
            if inline.contains(&(o.id, prop.group())) {
                continue;
            }
            out.push(Track {
                target: o.id,
                prop,
                interp,
                times,
                values,
            });
        }
    }
    out.extend(clip.tracks.iter().cloned());
    Ok((out, skipped))
}

/// Inverse bind matrices of a skin, Z-up, row-major (`Identity` -> identities; `Rest` -> from the
/// joints' current world transforms).
///
/// ```
/// use kiln_ir::*;
/// let mut s = Scene::new("x");
/// let j = s.add_object(Object::new(Id(0), "bone"));
/// let skin = Skin { id: Id(9), name: "k".into(), joints: vec![j], root: None, ibm: Ibm::Identity };
/// let m = kiln_io::load::skin_ibm(&s, &skin, &mut kiln_io::glb::Assets::new(".")).unwrap();
/// assert_eq!(m, vec![kiln_ir::math::IDENTITY]);
/// ```
pub fn skin_ibm(s: &Scene, skin: &Skin, assets: &mut Assets) -> Result<Vec<Mat4>, Error> {
    match &skin.ibm {
        Ibm::Identity => Ok(vec![kiln_ir::math::IDENTITY; skin.joints.len()]),
        Ibm::Rest => {
            let w = s.world_matrices();
            Ok(skin
                .joints
                .iter()
                .map(|j| crate::export::invert(w.get(j).unwrap_or(&kiln_ir::math::IDENTITY)))
                .collect())
        }
        Ibm::Ref(r) => {
            let (a, f) = asset_and(assets, r)?;
            let Frag::Skin(i) = f else {
                return Err(Error::Ref(format!("{}#{} is not a skin", r.file, r.frag)));
            };
            let k = a.doc.skins().nth(i).unwrap();
            let rd = k.reader(|b| a.buffers.get(b.index()).map(|v| v.as_slice()));
            let m: Vec<Mat4> = rd
                .read_inverse_bind_matrices()
                .map(|it| {
                    it.map(|c| {
                        let flat: [f32; 16] = std::array::from_fn(|i| c[i / 4][i % 4]);
                        conv::mat_g2b(&flat)
                    })
                    .collect()
                })
                .unwrap_or_default();
            if m.len() != skin.joints.len() {
                return Err(Error::Ref(format!(
                    "skin {}: {} matrices for {} joints",
                    skin.name,
                    m.len(),
                    skin.joints.len()
                )));
            }
            Ok(m)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_normals_every_face_is_flat() {
        // a sheet folded along its diagonal, and a triangle whose last corner is not there
        let mut p = PrimData {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 1.0]],
            uv0: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            indices: vec![0, 1, 2, 0, 2, 3, 0, 1, 9],
            ..Default::default()
        };
        flat(&mut p);
        assert_eq!((p.positions.len(), p.indices), (6, vec![0, 1, 2, 3, 4, 5]));
        assert_eq!((p.positions[4], p.uv0[5]), ([1.0, 1.0, 0.0], [0.0, 1.0]));
        assert_eq!(p.normals[..3], [[0.0, 0.0, 1.0]; 3]);
        let s = 3.0f32.sqrt().recip();
        assert!(p.normals[3..].iter().all(|n| [s, -s, s].iter().zip(n).all(|(a, b)| (a - b).abs() < 1e-6)), "{:?}", p.normals);
    }

    /// A mesh as gltfpack writes it: whole numbers everywhere, and parts of the largest only where the file says so.
    #[test]
    fn whole_numbers_in_a_mesh() {
        let mut bin: Vec<u8> = vec![];
        // places and directions, padded to four numbers
        bin.extend([0u16, 0, 0, 9, 4095, 0, 0, 9, 0, 4095, 2048, 9].iter().flat_map(|x| x.to_le_bytes()));
        bin.extend([0i8, 127, 0, 9, -128, 0, 0, 9, 0, 0, 127, 9].iter().flat_map(|x| x.to_le_bytes()));
        bin.extend([0u16, 0, 4095, 0, 0, 65535].iter().flat_map(|x| x.to_le_bytes()));
        bin.extend([-32768i16, 32767, 0, 9, 0, 0, 0, 9, 0, 0, 0, 9].iter().flat_map(|x| x.to_le_bytes()));
        let used = r#""extensionsUsed":["KHR_mesh_quantization"],"extensionsRequired":["KHR_mesh_quantization"],"#;
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},{used}"meshes":[{{"name":"M","primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,
            "TEXCOORD_0":2,"TEXCOORD_1":2,"TEXCOORD_2":2}},"targets":[{{"POSITION":3}}]}}]}}],
            "buffers":[{{"byteLength":72,"uri":"data:application/octet-stream;base64,{}"}}],
            "bufferViews":[{{"buffer":0,"byteLength":24,"byteStride":8}},{{"buffer":0,"byteOffset":24,"byteLength":12,"byteStride":4}},
            {{"buffer":0,"byteOffset":36,"byteLength":12}},{{"buffer":0,"byteOffset":48,"byteLength":24,"byteStride":8}}],
            "accessors":[{{"bufferView":0,"componentType":5123,"count":3,"type":"VEC3","min":[0,0,0],"max":[4095,4095,2048]}},
            {{"bufferView":1,"componentType":5120,"normalized":true,"count":3,"type":"VEC3"}},
            {{"bufferView":2,"componentType":5123,"count":3,"type":"VEC2"}},
            {{"bufferView":3,"componentType":5122,"normalized":true,"count":3,"type":"VEC3"}}]}}"#,
            crate::glb::base64_encode(&bin)
        );
        let dir = std::env::temp_dir().join(format!("kiln-whole-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let read = |name: &str, json: &str| {
            std::fs::write(dir.join(name), json).unwrap();
            let (mut a, r) = (Assets::new(&dir), AssetRef::parse(&format!("{name}#mesh:M")));
            (mesh_data(&mut a, &r).unwrap().prims.remove(0), mesh_bounds(&mut a, &r).unwrap().unwrap())
        };
        let (p, b) = read("own.gltf", &json);
        assert_eq!(p.positions, [[0.0, 0.0, 0.0], [4095.0, 0.0, 0.0], [0.0, -2048.0, 4095.0]]);
        assert_eq!(b, [[0.0, -2048.0, 0.0], [4095.0, 0.0, 4095.0]]);
        assert_eq!(p.normals, [[0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]]);
        assert_eq!(p.targets[0].positions[0], [-1.0, 0.0, 1.0]);
        let own = [[0.0, 0.0], [4095.0, 0.0], [0.0, 65535.0]];
        assert_eq!((p.uv0, p.uv1, p.uv_extra), (own.to_vec(), own.to_vec(), vec![own.to_vec()]));

        let part = json.replace(r#""count":3,"type":"VEC3","min""#, r#""normalized":true,"count":3,"type":"VEC3","min""#);
        let (p, b) = read("part.gltf", &part);
        assert_eq!((p.positions[1], b[1]), ([4095.0 / 65535.0, 0.0, 0.0], [4095.0 / 65535.0, 0.0, 4095.0 / 65535.0]));

        // without the extension a place on a picture is always a part, also when the file forgot to say it
        let (p, _) = read("old.gltf", &json.replace(used, ""));
        assert_eq!(p.uv0, [[0.0, 0.0], [4095.0 / 65535.0, 0.0], [0.0, 1.0]]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

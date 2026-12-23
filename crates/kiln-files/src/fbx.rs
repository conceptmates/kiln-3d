//! FBX through ufbx: meshes, materials, textures, bones, skins, shape keys and clips.
use crate::model::*;
use crate::{err, tex, Error, Opts, Up};
use std::collections::HashMap;

/// Clips are sampled at this rate, and keys a straight line replaces are left out.
const RATE: f64 = 30.0;

fn v3(v: ufbx::Vec3) -> V3 {
    [v.x as f32, v.y as f32, v.z as f32]
}
fn quat(q: ufbx::Quat) -> Quat {
    [q.x as f32, q.y as f32, q.z as f32, q.w as f32]
}
fn why(e: &ufbx::Error) -> Error {
    Error(format!("{} {}", e.description, e.info()).trim().to_string())
}

pub fn read(b: &[u8], o: &Opts) -> Result<Model, Error> {
    let cap = || ufbx::AllocatorOpts { memory_limit: 4 << 30, ..Default::default() };
    let s = ufbx::load_memory(
        b,
        ufbx::LoadOpts {
            temp_allocator: cap(),
            result_allocator: cap(),
            file_format: ufbx::FileFormat::Fbx,
            generate_missing_normals: true,
            normalize_normals: true,
            clean_skin_weights: true,
            // positions, bones and keys come out in metres with Y up, with no odd scale on the root
            target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
            target_unit_meters: 1.0,
            space_conversion: ufbx::SpaceConversion::ModifyGeometry,
            geometry_transform_handling: ufbx::GeometryTransformHandling::ModifyGeometry,
            inherit_mode_handling: ufbx::InheritModeHandling::Compensate,
            ..Default::default()
        },
    )
    .map_err(|e| why(&e))?;
    let mut m = Model::default();
    // the file's own root is node 0 only when it does something
    let root = &s.root_node.local_transform;
    let keep = o.scale.is_some() || o.up == Some(Up::Z) || v3(root.scale) != [1.0; 3] || quat(root.rotation) != [0.0, 0.0, 0.0, 1.0];
    let mut at: HashMap<u32, usize> = HashMap::new();
    for n in &s.nodes {
        if n.is_root && !keep {
            continue;
        }
        let name = if n.is_root { o.name.as_str() } else { &*n.element.name };
        let mut x = Node::new(name);
        x.t = v3(n.local_transform.translation);
        x.r = quat(n.local_transform.rotation);
        x.s = v3(n.local_transform.scale);
        if n.is_root {
            let k = o.scale.unwrap_or(1.0) as f32;
            x.s = x.s.map(|v| v * k);
            if o.up == Some(Up::Z) {
                x.r = [-std::f32::consts::FRAC_1_SQRT_2, 0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2];
            }
        }
        at.insert(n.element.typed_id, m.nodes.len());
        m.nodes.push(x);
    }
    for n in &s.nodes {
        if let (Some(i), Some(p)) = (at.get(&n.element.typed_id), n.parent.as_ref()) {
            m.nodes[*i].parent = at.get(&p.element.typed_id).copied();
        }
    }
    for x in &s.materials {
        let y = material(&mut m, x, o);
        m.mats.push(y);
    }
    let shapes = meshes(&s, &at, &mut m)?;
    if m.meshes.is_empty() && m.nodes.iter().all(|n| n.name.is_empty()) {
        return err("nothing in it");
    }
    for a in &s.anim_stacks {
        match clip(&s, a, &at, &shapes, &m) {
            Ok(c) if c.tracks.is_empty() => {}
            Ok(c) => m.clips.push(c),
            Err(e) => m.notes.push(format!("clip {}: {e}", a.element.name)),
        }
    }
    for (n, what) in [
        (s.lights.len(), "lights"),
        (s.cameras.len(), "cameras"),
        (s.nurbs_curves.len() + s.nurbs_surfaces.len(), "NURBS"),
        (s.constraints.len(), "constraints"),
        (s.cache_deformers.len(), "geometry caches"),
    ] {
        if n > 0 {
            m.notes.push(format!("{n} {what} left out"));
        }
    }
    Ok(m)
}

fn texture(m: &mut Model, map: &ufbx::MaterialMap, o: &Opts) -> Option<usize> {
    let t = map.texture.as_ref().filter(|_| map.texture_enabled)?;
    // a layered texture stands for the first file in it
    let file = t.file_textures.iter().next().map_or(&**t, |f| &**f);
    let names = [&*file.relative_filename, &*file.filename, &*file.absolute_filename];
    let name = names.into_iter().find(|n| !n.is_empty()).unwrap_or("");
    if !file.content.is_empty() {
        return tex::add(m, name, &file.content);
    }
    (!name.is_empty()).then(|| tex::file(m, &o.dir, name)).flatten()
}

fn material(m: &mut Model, x: &ufbx::Material, o: &Opts) -> Mat {
    let p = &x.pbr;
    let num = |a: &ufbx::MaterialMap, or: f32| if a.has_value { a.value_vec4.x as f32 } else { or };
    let rgb = |a: &ufbx::MaterialMap| {
        let v = a.value_vec4;
        if a.value_components < 3 { [v.x as f32; 3] } else { [v.x as f32, v.y as f32, v.z as f32] }
    };
    let mut y = Mat::new(&*x.element.name);
    y.base_tex = texture(m, &p.base_color, o);
    let f = num(&p.base_factor, 1.0);
    let c = if y.base_tex.is_some() { [1.0; 3] } else if p.base_color.has_value { rgb(&p.base_color) } else { [0.8; 3] };
    let c = if y.base_tex.is_some() { c } else { c.map(|v| (v * f).clamp(0.0, 1.0)) };
    // fully see-through is a broken export far more often than a wish
    let a = num(&p.opacity, 1.0).clamp(0.0, 1.0);
    y.base = [c[0], c[1], c[2], if a > 0.0 { a } else { 1.0 }];
    y.cut = y.base_tex.is_some() && p.opacity.texture.is_some();
    y.metal = num(&p.metalness, 0.0).clamp(0.0, 1.0);
    y.rough = if p.glossiness.has_value && !p.roughness.has_value {
        1.0 - num(&p.glossiness, 0.5).clamp(0.0, 1.0)
    } else {
        num(&p.roughness, 0.5).clamp(0.0, 1.0)
    };
    let (r, k) = (texture(m, &p.roughness, o), texture(m, &p.metalness, o));
    if r.is_some() || k.is_some() {
        y.mr_tex = tex::pack(m, r, k, &mut y);
    }
    y.normal_tex = texture(m, &p.normal_map, o)
        .or_else(|| texture(m, &x.fbx.bump, o))
        .filter(|i| tex::is_normal_map(&m.images[*i]));
    y.emit_tex = texture(m, &p.emission_color, o);
    let e = num(&p.emission_factor, 1.0);
    y.emit = if y.emit_tex.is_some() { [1.0; 3] } else { rgb(&p.emission_color).map(|v| (v * e).max(0.0)) };
    if !p.emission_color.has_value && y.emit_tex.is_none() {
        y.emit = [0.0; 3];
    }
    y
}

/// Blend channels: element id -> (nodes with the mesh, place among its shape keys, number of them).
type Shapes = HashMap<u32, (Vec<usize>, usize, usize)>;

fn meshes(s: &ufbx::Scene, at: &HashMap<u32, usize>, m: &mut Model) -> Result<Shapes, Error> {
    let mut shapes = Shapes::new();
    let mut soup = vec![];
    for x in &s.meshes {
        let on: Vec<usize> = x.element.instances.iter().filter_map(|n| at.get(&n.element.typed_id).copied()).collect();
        if on.is_empty() || x.num_triangles == 0 {
            continue;
        }
        if x.num_triangles > crate::MAX_TRIS {
            return err(format!("{} triangles are more than Kiln takes", x.num_triangles));
        }
        let skin = x.skin_deformers.iter().next();
        let mut out = Mesh { name: x.element.name.to_string(), ..Default::default() };
        if out.name.is_empty() {
            out.name.clone_from(&m.nodes[on[0]].name);
        }
        // shape keys: how far each point of the mesh moves
        let mut moves: Vec<Vec<V3>> = vec![];
        let chans: Vec<_> = x.blend_deformers.iter().flat_map(|d| d.channels.iter()).collect();
        for c in &chans {
            let Some(shape) = c.keyframes.last().map(|k| &k.shape) else { continue };
            let mut v = vec![[0f32; 3]; x.num_vertices];
            for (i, d) in shape.offset_vertices.iter().zip(shape.position_offsets.iter()) {
                if let Some(v) = v.get_mut(*i as usize) {
                    *v = v3(*d);
                }
            }
            shapes.insert(c.element.element_id, (on.clone(), moves.len(), 0));
            out.targets.push((c.element.name.to_string(), (c.weight as f32).clamp(-10.0, 10.0)));
            moves.push(v);
        }
        for c in &chans {
            if let Some(k) = shapes.get_mut(&c.element.element_id) {
                k.2 = moves.len();
            }
        }
        // the four strongest bones of each point
        let mut joints: Vec<usize> = vec![];
        let mut bone_of: Vec<Option<u16>> = vec![];
        let mut ibm = vec![];
        if let Some(d) = skin {
            for c in &d.clusters {
                let node = c.bone_node.as_ref().and_then(|n| at.get(&n.element.typed_id));
                bone_of.push(node.map(|_| joints.len() as u16));
                if let Some(n) = node {
                    joints.push(*n);
                    let g = &c.geometry_to_bone;
                    ibm.push([g.m00, g.m10, g.m20, 0.0, g.m01, g.m11, g.m21, 0.0, g.m02, g.m12, g.m22, 0.0, g.m03, g.m13, g.m23, 1.0].map(|v| v as f32));
                }
            }
            if joints.len() > usize::from(u16::MAX) {
                return err(format!("{} bones on one mesh", joints.len()));
            }
        }
        let weights: Vec<([u16; 4], [f32; 4])> = match skin.filter(|_| !joints.is_empty()) {
            None => vec![],
            Some(d) => (0..x.num_vertices)
                .map(|i| {
                    let mut w: Vec<(u16, f32)> = d.vertices.get(i).map_or(vec![], |v| {
                        let r = v.weight_begin as usize..(v.weight_begin + v.num_weights) as usize;
                        let ws = d.weights.get(r).unwrap_or(&[]);
                        ws.iter().filter_map(|w| Some(((*bone_of.get(w.cluster_index as usize)?)?, w.weight as f32))).collect()
                    });
                    w.sort_by(|a, b| b.1.total_cmp(&a.1));
                    w.truncate(4);
                    let sum: f32 = w.iter().map(|w| w.1).sum();
                    let (mut j, mut k) = ([0; 4], [0.0; 4]);
                    for (i, (a, b)) in w.iter().enumerate().filter(|_| sum > 0.0) {
                        (j[i], k[i]) = (*a, b / sum);
                    }
                    if sum <= 0.0 {
                        k[0] = 1.0;
                    }
                    (j, k)
                })
                .collect(),
        };
        for part in x.material_parts.iter().filter(|p| p.num_triangles > 0) {
            let inst = x.element.instances.iter().next();
            let mats = if x.materials.is_empty() { inst.map(|n| &n.materials) } else { Some(&x.materials) };
            let mut p = Prim {
                mat: mats.and_then(|l| l.get(part.index as usize)).map(|y| y.element.typed_id as usize),
                targets: vec![vec![]; moves.len()],
                ..Default::default()
            };
            let mut seen: HashMap<[u32; 5], u32> = HashMap::new();
            for f in &part.face_indices {
                let n = ufbx::triangulate_face_vec(&mut soup, x, x.faces[*f as usize]) as usize;
                for ix in soup.iter().take(n * 3).map(|i| *i as usize) {
                    let id = |l: &[u32], e: bool| if e { l.get(ix).copied().unwrap_or(0) } else { 0 };
                    let vert = x.vertex_indices[ix];
                    let nor = id(&x.vertex_normal.indices, x.vertex_normal.exists);
                    let uv = id(&x.vertex_uv.indices, x.vertex_uv.exists);
                    let col = id(&x.vertex_color.indices, x.vertex_color.exists);
                    let pos = id(&x.vertex_position.indices, true);
                    let next = p.pos.len() as u32;
                    let i = *seen.entry([vert, pos, nor, uv, col]).or_insert(next);
                    p.idx.push(i);
                    if i != next {
                        continue;
                    }
                    p.pos.push(v3(x.vertex_position.values[pos as usize]));
                    if x.vertex_normal.exists {
                        p.nor.push(crate::mesh::unit(v3(x.vertex_normal.values[nor as usize])));
                    }
                    if x.vertex_uv.exists {
                        let t = x.vertex_uv.values[uv as usize];
                        p.uv.push([t.x as f32, 1.0 - t.y as f32]);
                    }
                    if x.vertex_color.exists {
                        let c = x.vertex_color.values[col as usize];
                        p.col.push([tex::linear(c.x as f32), tex::linear(c.y as f32), tex::linear(c.z as f32), c.w as f32]);
                    }
                    if let Some((j, w)) = weights.get(vert as usize) {
                        p.joints.push(*j);
                        p.weights.push(*w);
                    }
                    for (t, v) in p.targets.iter_mut().zip(&moves) {
                        t.push(v[vert as usize]);
                    }
                }
            }
            if p.pos.iter().flatten().any(|v| !v.is_finite()) {
                return err(format!("mesh {}: points that are not numbers", out.name));
            }
            out.prims.push(p);
        }
        if out.prims.is_empty() {
            continue;
        }
        let sk = (!joints.is_empty()).then(|| {
            m.skins.push(Skin { name: out.name.clone(), joints, ibm });
            m.skins.len() - 1
        });
        for n in on {
            m.nodes[n].mesh = Some(m.meshes.len());
            m.nodes[n].skin = sk;
        }
        m.meshes.push(out);
    }
    Ok(shapes)
}

/// Keys with rising times (a step has two at one time).
fn rising<T>(it: impl Iterator<Item = (f32, T)>) -> Vec<(f32, T)> {
    let mut v: Vec<(f32, T)> = vec![];
    for k in it {
        if v.last().is_none_or(|l| k.0 > l.0) {
            v.push(k);
        }
    }
    v
}

fn clip(s: &ufbx::Scene, a: &ufbx::AnimStack, at: &HashMap<u32, usize>, shapes: &Shapes, m: &Model) -> Result<Clip, Error> {
    if a.time_end - a.time_begin > 3600.0 {
        return err("longer than an hour, left out");
    }
    let b = ufbx::bake_anim(
        s,
        &a.anim,
        ufbx::BakeOpts {
            trim_start_time: true,
            resample_rate: RATE,
            key_reduction_enabled: true,
            key_reduction_rotation: true,
            ..Default::default()
        },
    )
    .map_err(|e| why(&e))?;
    let mut c = Clip { name: a.element.name.to_string(), tracks: vec![] };
    for n in &b.nodes {
        let Some(&i) = at.get(&n.typed_id) else { continue };
        let rest = &m.nodes[i];
        let t = rising(n.translation_keys.iter().map(|k| (k.time as f32, v3(k.value))));
        let r = rising(n.rotation_keys.iter().map(|k| (k.time as f32, quat(k.value))));
        let z = rising(n.scale_keys.iter().map(|k| (k.time as f32, v3(k.value))));
        // a channel that only holds the rest value says nothing
        let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        if !t.iter().all(|k| near(&k.1, &rest.t)) {
            c.tracks.push((i, Keys::Move(t)));
        }
        if !r.iter().all(|k| near(&k.1, &rest.r) || near(&k.1.map(|x| -x), &rest.r)) {
            c.tracks.push((i, Keys::Turn(r)));
        }
        if !z.iter().all(|k| near(&k.1, &rest.s)) {
            c.tracks.push((i, Keys::Scale(z)));
        }
    }
    // shape keys of one mesh go into one track
    type Weights = Vec<(f32, f32)>;
    type Track = (usize, Vec<(usize, Weights)>);
    let mut by: HashMap<Vec<usize>, Track> = HashMap::new();
    for e in &b.elements {
        let Some((on, k, n)) = shapes.get(&e.element_id) else { continue };
        for p in e.props.iter().filter(|p| &*p.name == "DeformPercent") {
            let v = rising(p.keys.iter().map(|k| (k.time as f32, k.value.x as f32 / 100.0)));
            by.entry(on.clone()).or_insert((*n, vec![])).1.push((*k, v));
        }
    }
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort_by(|a, b| a.0.cmp(&b.0));
    for (on, (n, tracks)) in by {
        let mut times: Vec<f32> = tracks.iter().flat_map(|t| t.1.iter().map(|k| k.0)).collect();
        times.sort_by(f32::total_cmp);
        times.dedup();
        for i in on {
            let Some(mesh) = m.nodes[i].mesh.map(|x| &m.meshes[x]) else { continue };
            let keys = times
                .iter()
                .map(|t| {
                    let mut v: Vec<f32> = (0..n).map(|k| mesh.targets.get(k).map_or(0.0, |t| t.1)).collect();
                    for (k, tr) in &tracks {
                        v[*k] = sample(tr, *t);
                    }
                    (*t, v)
                })
                .collect();
            c.tracks.push((i, Keys::Shape(keys)));
        }
    }
    Ok(c)
}

fn sample(k: &[(f32, f32)], t: f32) -> f32 {
    let i = k.partition_point(|k| k.0 <= t);
    match (i.checked_sub(1).and_then(|i| k.get(i)), k.get(i)) {
        (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (t - a.0) / (b.0 - a.0),
        (Some(a), None) | (None, Some(a)) => a.1,
        (None, None) => 0.0,
    }
}

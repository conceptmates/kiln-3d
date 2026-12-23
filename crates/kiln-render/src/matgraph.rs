//! Material graphs on the native renderers: compile each IR graph and hang it on the Jolteon material.
use jolteon_ir::{KilnGraph, Scene as JScene, Texture2D, Vec3};
use kiln_ir::matgraph::takes;
use kiln_ir::{MatArg, Material, TexSlot};
use std::sync::Arc;

/// Attach the graphs of `mats` to the loaded materials (matched by name). Problems become warnings: the material
/// then keeps its plain values.
pub(crate) fn attach(mats: &[Material], assets: &kiln_io::glb::Assets, js: &mut JScene, warnings: &mut Vec<String>) {
    // a picture is on the card once, however many graphs read it
    let mut have = std::collections::HashMap::new();
    for m in mats {
        let Some(g) = &m.graph else { continue };
        let mut p = match kiln_mat::compile(g, m) {
            Ok(p) => p,
            Err(e) => {
                warnings.push(format!("mat {}: {} ({})", m.name, e.msg, e.hint));
                continue;
            }
        };
        let mut ids = vec![];
        for i in &p.images {
            if let Some(id) = on_line(m, js, i).or_else(|| have.get(&(i.file.clone(), i.srgb)).copied()) {
                ids.push(id);
                continue;
            }
            let path = assets.path(&i.file);
            let tex = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| jolteon_cpu::loaders::decode_image_rgba(&b));
            ids.push(js.textures.len() as u32);
            have.insert((i.file.clone(), i.srgb), js.textures.len() as u32);
            js.textures.push(match tex {
                Ok((w, h, px)) => Texture2D::from_rgba8(i.file.as_str(), w, h, px, i.srgb),
                Err(e) => {
                    // Blender shows a missing image as magenta too
                    warnings.push(format!("mat {}: image {}: {e}", m.name, path.display()));
                    Texture2D::from_rgba8(i.file.as_str(), 1, 1, vec![255, 0, 255, 255], i.srgb)
                }
            });
        }
        for &(w, k) in &p.image_words {
            p.words[w as usize] = ids[k as usize];
        }
        let emits = kiln_mat::emits(g, m);
        let light = emits.then(|| light(&p, m, js, &ids));
        let glass = g.out("transmission").filter(|_| takes(m, "transmission"));
        let graph = Arc::new(KilnGraph {
            words: p.words,
            time: p.time,
            uses_gen: p.uses_gen,
            load: p.load,
            alpha_load: p.alpha_load,
            glass: glass.is_some_and(|a| !matches!(a, MatArg::F(_))),
            light,
        });
        for j in js.materials.iter_mut().filter(|j| j.name == m.name) {
            j.kiln_graph = Some(graph.clone());
            let p = &mut j.pbr;
            // A lobe the graph drives is on in the static flags; its weight comes from the graph per point.
            if g.out("clearcoat").is_some() && takes(m, "clearcoat") {
                p.coat_weight = p.coat_weight.max(1.0);
            }
            // Rays that ask the material alone, for shadows and behind glass in fast mode: clear if the graph is one value,
            // solid if it varies.
            match glass {
                Some(MatArg::F(x)) => p.transmission_weight = x.clamp(0.0, 1.0),
                Some(_) => p.transmission_weight = 0.0,
                None => {}
            }
            // coloured glass (m20): a colour from the graph tints per point, one on the line also the shadow in fast mode
            if (graph.glass || p.transmission_weight > 0.0) && p.transmission_depth <= 0.0 && !m.extras.contains_key("jolteon_transmission_color") {
                p.flags |= jolteon_ir::LOBE_GLASS_TINT;
                if g.out("base").is_none() {
                    p.transmission_color = p.base_color.map(|c| c.clamp(0.0, 1.0).sqrt());
                }
            }
            if emits {
                // colour and strength come from the program; it reads the colour alone
                (p.emission_color, p.emission_luminance) = (m.emit, 1.0);
            }
            p.recompute_flags();
            if emits || m.toon.is_some() {
                p.flags |= jolteon_ir::LOBE_EMISSION;
            }
            if graph.glass {
                p.flags |= jolteon_ir::LOBE_TRANSMISSION;
            }
        }
    }
}

/// The texture that the line of `m` has loaded for the same picture (`image(base_tex, p)`).
fn on_line(m: &Material, js: &JScene, i: &kiln_mat::Image) -> Option<u32> {
    let t = m.tex.iter().find(|t| t.src.to_string() == i.file)?;
    // the way to read it belongs to the texture; the usual one is every graph's
    if (t.wrap, t.filter) != Default::default() {
        return None;
    }
    let j = &js.materials.iter().find(|j| j.name == m.name)?.textures;
    let id = match t.slot {
        TexSlot::Base => j.base_color,
        TexSlot::Mr => j.metallic_roughness,
        TexSlot::Normal => j.normal,
        TexSlot::Emit => j.emissive,
        _ => None,
    }?;
    js.textures.get(id as usize).filter(|t| t.is_srgb == i.srgb).map(|_| id)
}

/// Points looked at, over all the meshes of a material.
const LOOKS: usize = 128;

/// How bright the graph `p` of `m` glows on the whole: the mean over points spread over its meshes, each at another time.
/// In fog the path tracer aims rays at what glows (k115), by this number; it steers rays and changes no light. What glows
/// only in spots that no point met still counts, faintly.
fn light(p: &kiln_mat::Program, m: &Material, js: &JScene, ids: &[u32]) -> f32 {
    let is = |i: &u32| js.materials.get(*i as usize).is_some_and(|j| j.name == m.name);
    let mut tris = vec![];
    for (i, o) in js.objects.iter().enumerate() {
        let Some(mesh) = js.meshes.get(o.mesh_idx) else { continue };
        let has = |t: &usize| o.material_override.as_ref().or_else(|| mesh.tri_materials.get(*t)).is_some_and(is);
        // a mesh of millions of triangles: every so many
        let step = mesh.indices.len() / 4096 + 1;
        tris.extend((0..mesh.indices.len()).step_by(step).filter(has).map(|t| (i, t)));
    }
    let (mut p, up) = (p.clone(), |v: Vec3| [v.x, -v.z, v.y]);
    let look = |i: usize, uv: [f32; 2], _: bool| {
        let t = ids.get(i).and_then(|i| js.textures.get(*i as usize));
        t.map_or([1.0; 4], |t| {
            let c = t.sample_nearest(uv[0], 1.0 - uv[1]);
            [c.x, c.y, c.z, c.w]
        })
    };
    let n = tris.len().clamp(1, LOOKS);
    let sum: f32 = (0..n).filter_map(|k| Some((k, *tris.get(k * tris.len() / n)?))).map(|(k, (i, t))| {
        let (o, mesh) = (&js.objects[i], &js.meshes[js.objects[i].mesh_idx]);
        let ends = mesh.indices[t].map(|v| v as usize);
        let mid = |of: &[Vec3]| ends.iter().filter_map(|v| of.get(*v)).fold(Vec3::ZERO, |a, v| a + *v) * (1.0 / 3.0);
        let (q, n) = (mid(&mesh.positions), mid(&mesh.normals).normalize());
        let (lo, size) = (mesh.bounds.min, mesh.bounds.max - mesh.bounds.min);
        let part = |x: f32, lo: f32, size: f32| (x - lo) / size.max(1e-9);
        // `obj` is in metres, as the shaders have it
        let long = |x, y, z| o.transform.transform_vector(Vec3::new(x, y, z)).len().max(1e-18);
        let big = Vec3::new(long(1.0, 0.0, 0.0), long(0.0, 1.0, 0.0), long(0.0, 0.0, 1.0));
        let at = kiln_mat::At {
            pos: o.transform.transform_point(q).to_array(),
            obj: up(q * big),
            // along the object's own axes, like `obj`
            gen: [part(q.x, lo.x, size.x), 1.0 - part(q.z, lo.z, size.z), part(q.y, lo.y, size.y)],
            normal: o.transform.transform_vector(n).normalize().to_array(),
            own_normal: up(Vec3::new(n.x / big.x, n.y / big.y, n.z / big.z).normalize()),
            uv: mesh.uvs.get(ends[0]).map_or([0.0; 2], |t| [t.x, 1.0 - t.y]),
            place: o.transform.transform_point(Vec3::ZERO).to_array(),
            rnd: kiln_mat::object_random(&o.name),
            emit: m.emit,
        };
        let time = k as f32 * 0.37;
        p.emission(&at, time, time * 24.0, &look).iter().fold(0.0f32, |a, c| a.max(*c))
    }).sum();
    (sum / n as f32).max(1e-3)
}

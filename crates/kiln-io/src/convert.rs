//! OBJ, STL, PLY, FBX and BVH files (crate `kiln-files`): in as a `.glb` next to the scene, out as meshes.
//!
//! The `.glb` goes to `assets/import/<name>-<hash>.glb` beside the `.kiln` file. From there on the scene refers to it as
//! to any other glTF, so nothing else in Kiln knows about the format it came from.
use crate::glb::{self, Asset};
use crate::import::{import_gltf, ImportOpts, Imported};
use crate::Error;
use gltf::Semantic;
pub use kiln_files::{self as files, kind, Up};
use std::path::Path;

/// Folder of converted files, next to the scene.
pub const DIR: &str = "assets/import";

/// Scale and up axis of a file that does not say them itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct How {
    /// Metres per unit.
    pub scale: Option<f64>,
    pub up: Option<Up>,
    /// MetaHuman faces: see [`kiln_files::face`].
    pub face: String,
    /// MetaHumans: the bones too.
    pub bones: bool,
    /// Frames per second of the scene.
    pub fps: Option<f32>,
}

fn bad(p: &Path) -> impl Fn(kiln_files::Error) -> Error + '_ {
    move |e| Error::Io(p.display().to_string(), e.0)
}

/// Read a file `kiln-files` knows.
pub fn read(path: &Path, how: How) -> Result<kiln_files::Model, Error> {
    let dna = kind(path) == Some("dna");
    if !dna && (how.bones || !how.face.is_empty()) {
        return Err(bad(path)(kiln_files::Error("face= and bones= are for MetaHuman .dna files".into())));
    }
    let o = kiln_files::Opts { scale: how.scale, up: how.up, face: how.face, bones: how.bones, fps: how.fps, ..Default::default() };
    kiln_files::read(path, &o).map_err(bad(path))
}

/// Write `m` as a `.glb` below `base`; its path relative to `base`. The same content is written once.
pub fn keep(m: &kiln_files::Model, stem: &str, base: &Path) -> Result<String, Error> {
    let b = m.glb();
    let h = b.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    let stem: String = stem.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
    let rel = format!("{DIR}/{stem}-{:08x}.glb", h as u32);
    let p = base.join(&rel);
    let io = |e: std::io::Error| Error::Io(p.display().to_string(), e.to_string());
    if !p.exists() {
        std::fs::create_dir_all(base.join(DIR)).map_err(io)?;
        let t = p.with_extension("part");
        std::fs::write(&t, b).and_then(|()| std::fs::rename(&t, &p)).map_err(io)?;
    }
    Ok(rel)
}

/// Import a glTF, OBJ, STL, PLY, FBX or BVH file. `opts.base` is the folder of the `.kiln` file.
pub fn import_file(path: &Path, opts: &ImportOpts, how: How) -> Result<Imported, Error> {
    let mut r = if kind(path).is_none() {
        if how.up.is_some() {
            return Err(Error::Gltf("up= is for OBJ, STL, PLY, FBX and BVH; a glTF always has Y up".into()));
        }
        let known = path.extension().is_some_and(|e| ["glb", "gltf"].iter().any(|k| e.eq_ignore_ascii_case(k)));
        if !known && path.is_file() {
            let m = format!("not a file Kiln imports (glb, gltf, {})", kiln_files::READS.join(", "));
            return Err(Error::Io(path.display().to_string(), m));
        }
        import_gltf(path, opts)?
    } else {
        let m = read(path, how)?;
        let base = opts.base.clone().unwrap_or_default();
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let rel = keep(&m, &stem, &base)?;
        let o = ImportOpts { asset_ref: rel.clone(), name: opts.name.clone().or(Some(stem)), ..opts.clone() };
        let mut r = import_gltf(&base.join(&rel), &o)?;
        let ext = kind(path).unwrap_or_default();
        r.dropped.extend(m.notes.iter().map(|n| format!("{ext} ({n})")));
        return Ok(r);
    };
    if let Some(k) = how.scale {
        let k = k as f32;
        for o in r.scene.objects.iter_mut().filter(|o| o.parent.is_none()) {
            o.xf.pos = o.xf.pos.map(|v| v * k);
            o.xf.scale = o.xf.scale.map(|v| v * k);
        }
    }
    Ok(r)
}

/// The nodes, meshes, materials and pictures of a glTF.
pub fn model(a: &Asset) -> kiln_files::Model {
    let mut m = kiln_files::Model::default();
    let mut img = vec![None; a.doc.images().count()];
    let mut tex = |m: &mut kiln_files::Model, t: Option<gltf::Texture>| {
        let i = t?.source().index();
        if img[i].is_none() {
            let (b, _) = a.image(i).ok()?;
            let name = a.doc.images().nth(i).and_then(|x| x.name().map(String::from)).unwrap_or_else(|| format!("img{i}"));
            img[i] = kiln_files::tex::add(m, &name, &b);
        }
        img[i]
    };
    for x in a.doc.materials() {
        let p = x.pbr_metallic_roughness();
        let mut y = kiln_files::Mat::new(x.name().unwrap_or("material"));
        y.base = p.base_color_factor();
        (y.metal, y.rough) = (p.metallic_factor(), p.roughness_factor());
        let k = x.emissive_strength().unwrap_or(1.0);
        y.emit = x.emissive_factor().map(|v| v * k);
        y.base_tex = tex(&mut m, p.base_color_texture().map(|t| t.texture()));
        y.normal_tex = tex(&mut m, x.normal_texture().map(|t| t.texture()));
        y.emit_tex = tex(&mut m, x.emissive_texture().map(|t| t.texture()));
        m.mats.push(y);
    }
    for x in a.doc.meshes() {
        let mut out = kiln_files::Mesh { name: x.name().unwrap_or("mesh").into(), ..Default::default() };
        for p in x.primitives().filter(|p| p.mode() == gltf::mesh::Mode::Triangles) {
            let r = p.reader(|b| a.buffers.get(b.index()).map(Vec::as_slice));
            let pos: Vec<_> = a.numbers(p.get(&Semantic::Positions), |v| v);
            out.prims.push(kiln_files::Prim {
                nor: a.numbers(p.get(&Semantic::Normals), |v| v),
                uv: a.numbers(p.get(&Semantic::TexCoords(0)), |v| v),
                col: r.read_colors(0).map(|c| c.into_rgba_f32().collect()).unwrap_or_default(),
                idx: r.read_indices().map_or_else(|| (0..pos.len() as u32).collect(), |i| i.into_u32().collect()),
                mat: p.material().index(),
                pos,
                ..Default::default()
            });
        }
        m.meshes.push(out);
    }
    for x in a.doc.nodes() {
        let mut n = kiln_files::Node::new(x.name().unwrap_or("node"));
        (n.t, n.r, n.s) = x.transform().decomposed();
        n.mesh = x.mesh().map(|m| m.index());
        m.nodes.push(n);
    }
    for x in a.doc.nodes() {
        for c in x.children() {
            m.nodes[c.index()].parent = Some(x.index());
        }
    }
    m
}

/// A glTF in memory (what [`crate::export::export`] returns) as an [`Asset`].
pub fn asset(b: &[u8]) -> Result<Asset, Error> {
    let (json, bin) = glb::split(b)?;
    let doc = glb::parse_json(json)?;
    Ok(Asset { path: Default::default(), doc, buffers: bin.map(<[u8]>::to_vec).into_iter().collect() })
}

/// Write the visible meshes of `s` to `out` (`.obj`, `.stl` or `.ply`), as they stand on the first frame; the files.
pub fn export_mesh(s: &kiln_ir::Scene, assets: &mut glb::Assets, out: &Path) -> Result<Vec<String>, Error> {
    let kind = out.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    // no file of these kinds takes a liquid, smoke or a sea: a box or a speck would stand there
    let dry = crate::liquid::without(s);
    let (mut low, _) = crate::phys::lowered_all(&dry, assets)?;
    if !assets.gas.is_empty() {
        crate::gas::hide(&assets.gas, low.to_mut());
    }
    if !assets.seas.is_empty() {
        crate::water::hide(&assets.seas, low.to_mut());
    }
    let e = crate::export::export(&low, assets)?;
    let mut m = model(&asset(&e.glb)?);
    for (n, id) in m.nodes.iter_mut().zip(&e.nodes) {
        if low.object(*id).is_some_and(|o| !o.visible) {
            n.mesh = None;
        }
    }
    let stem = out.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let files = kiln_files::write(&m, &kind, &stem).map_err(bad(out))?;
    let mut names = vec![];
    for (n, b) in files {
        let p = out.with_file_name(&n);
        std::fs::write(&p, b).map_err(|e| Error::Io(p.display().to_string(), e.to_string()))?;
        names.push(p.display().to_string());
    }
    Ok(names)
}

/// The first motion of a file on the skeleton `tgt`: a clip for its nodes, how many bones follow, and seconds.
pub fn motion(path: &Path, tgt: &kiln_files::Model, how: How, fps: f64) -> Result<(kiln_files::Clip, usize, f32), Error> {
    let src = if kind(path).is_some() { read(path, how)? } else { moving(&Asset::open(path)?) };
    let clip = src.clips.first().ok_or_else(|| Error::Io(path.display().to_string(), "no motion in it".into()))?;
    let (c, n) = kiln_files::retarget::retarget(&src, clip, tgt, fps).map_err(bad(path))?;
    let last = c.tracks.iter().find_map(|t| match &t.1 {
        kiln_files::Keys::Turn(v) => v.last().map(|k| k.0),
        _ => None,
    });
    Ok((c, n, last.unwrap_or(0.0)))
}

/// The nodes of a glTF and its first animation.
fn moving(a: &Asset) -> kiln_files::Model {
    use gltf::animation::util::ReadOutputs as R;
    let mut m = model(a);
    for x in a.doc.animations().take(1) {
        let mut c = kiln_files::Clip { name: x.name().unwrap_or("motion").into(), ..Default::default() };
        for ch in x.channels() {
            let r = ch.reader(|b| a.buffers.get(b.index()).map(Vec::as_slice));
            let Some(t) = r.read_inputs() else { continue };
            // cubic keys come with their tangents: the value is the middle one
            let cubic = ch.sampler().interpolation() == gltf::animation::Interpolation::CubicSpline;
            let (skip, step) = if cubic { (1, 3) } else { (0, 1) };
            let k = match r.read_outputs() {
                Some(R::Translations(v)) => kiln_files::Keys::Move(t.zip(v.skip(skip).step_by(step)).collect()),
                Some(R::Rotations(v)) => kiln_files::Keys::Turn(t.zip(v.into_f32().skip(skip).step_by(step)).collect()),
                _ => continue,
            };
            c.tracks.push((ch.target().node().index(), k));
        }
        m.clips.push(c);
    }
    m
}

/// Clip of a motion file for the skeleton below object `onto`: written as a `.glb` whose nodes carry the names of the
/// scene's joints. Returns the path of the file, the clip's name in it, how many bones follow, and its seconds.
pub fn motion_onto(path: &Path, s: &kiln_ir::Scene, onto: kiln_ir::Id, base: &Path, how: How) -> Result<(String, String, usize, f32), Error> {
    let mut t = kiln_files::Model::default();
    let mut at = std::collections::HashMap::new();
    let under = |mut id: kiln_ir::Id| loop {
        if id == onto {
            return true;
        }
        match s.object(id).and_then(|o| o.parent) {
            Some(p) => id = p,
            None => return false,
        }
    };
    for o in s.objects.iter().filter(|o| under(o.id)) {
        let mut n = kiln_files::Node::new(&o.name);
        (n.t, n.r, n.s) = crate::conv::ir_to_trs(&o.xf, false, false);
        at.insert(o.id, t.nodes.len());
        t.nodes.push(n);
    }
    for o in &s.objects {
        if let (Some(i), Some(p)) = (at.get(&o.id), o.parent.and_then(|p| at.get(&p))) {
            t.nodes[*i].parent = Some(*p);
        }
    }
    let (mut c, n, secs) = motion(path, &t, how, f64::from(s.timeline.fps))?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    c.name.clone_from(&stem);
    t.clips = vec![c];
    Ok((keep(&t, &stem, base)?, stem, n, secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_obj_comes_in_and_a_scene_goes_out() {
        let d = std::env::temp_dir().join(format!("kiln-convert-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.obj"), "o Tri\nv 0 0 0\nv 1 0 0\nv 0 2 0\nf 1 2 3\n").unwrap();
        let o = ImportOpts { base: Some(d.clone()), ..Default::default() };
        let r = import_file(&d.join("a.obj"), &o, How { scale: Some(0.5), ..Default::default() }).unwrap();
        let mut a = glb::Assets::new(&d);
        let kiln_ir::MeshSrc::Ref(f) = &r.scene.meshes[0].src else { panic!() };
        let m = crate::load::mesh_data(&mut a, f).unwrap();
        assert!(m.prims[0].positions.contains(&[0.0, 0.0, 1.0]), "{:?}", m.prims[0].positions);
        // the scene text is stable: a second import gives the same file
        assert_eq!(import_file(&d.join("a.obj"), &o, How { scale: Some(0.5), ..Default::default() }).unwrap().scene, r.scene);
        for k in ["obj", "stl", "ply"] {
            let f = export_mesh(&r.scene, &mut a, &d.join(format!("out.{k}"))).unwrap();
            assert_eq!(read(Path::new(&f[0]), How { scale: Some(1.0), ..Default::default() }).unwrap().triangles(), 1);
        }
        assert!(import_file(&d.join("out.mtl"), &o, How::default()).unwrap_err().to_string().contains("not a file Kiln imports"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}

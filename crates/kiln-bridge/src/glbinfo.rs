//! What the compiler needs to know about a referenced glTF asset (JSON chunk only): node names and
//! kinds, parents, mesh primitives (material, triangle count), animation and image use, and the
//! glTF-only IR import (no extras) that tells whether an IR entity still equals its asset.
use kiln_io::glb::{read_doc, resolve, Frag};
use kiln_io::import::{import_doc, ImportOpts};
use kiln_ir::Scene;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// glTF node kinds that matter for adoption.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Mesh,
    Camera,
    Light,
    Empty,
}

/// One referenced glTF file.
pub struct GlbInfo {
    /// Absolute path (what Blender imports).
    pub path: PathBuf,
    pub names: Vec<Option<String>>,
    pub kind: Vec<NodeKind>,
    pub parent: Vec<Option<usize>>,
    pub node_mesh: Vec<Option<usize>>,
    /// Per glTF mesh: (material index, triangles) per primitive.
    pub prims: Vec<Vec<(Option<usize>, usize)>>,
    /// Images the importer loads (used by some glTF material texture).
    pub imgs_in_mats: HashSet<usize>,
    pub n_materials: usize,
    /// glTF-only IR import (no extras): the asset's own values.
    pub baseline: Option<Scene>,
    by_name: HashMap<String, usize>,
    doc: gltf::Document,
}

impl GlbInfo {
    /// Read a glTF/GLB's JSON and build the info (`baseline` import errors are tolerated).
    pub fn open(path: &Path) -> Result<GlbInfo, String> {
        let doc = read_doc(path).map_err(|e| e.to_string())?;
        let n = doc.nodes().count();
        let mut parent = vec![None; n];
        let mut kind = vec![NodeKind::Empty; n];
        let mut names = vec![None; n];
        let mut node_mesh = vec![None; n];
        let mut by_name = HashMap::new();
        for nd in doc.nodes() {
            let i = nd.index();
            for c in nd.children() {
                parent[c.index()] = Some(i);
            }
            names[i] = nd.name().map(str::to_string);
            if let Some(nm) = nd.name() {
                by_name.entry(nm.to_string()).or_insert(i);
            }
            node_mesh[i] = nd.mesh().map(|m| m.index());
            kind[i] = if nd.mesh().is_some() {
                NodeKind::Mesh
            } else if nd.camera().is_some() {
                NodeKind::Camera
            } else if nd.light().is_some() {
                NodeKind::Light
            } else {
                NodeKind::Empty
            };
        }
        let prims = doc
            .meshes()
            .map(|m| {
                m.primitives()
                    .map(|p| {
                        let n = match p.indices() {
                            Some(a) => a.count(),
                            None => p.get(&gltf::Semantic::Positions).map_or(0, |a| a.count()),
                        };
                        (p.material().index(), n / 3)
                    })
                    .collect()
            })
            .collect();
        let mut imgs_in_mats = HashSet::new();
        let tex_img = |t: gltf::Texture| t.source().index();
        for m in doc.materials() {
            let pbr = m.pbr_metallic_roughness();
            let mut add = |t: Option<gltf::Texture>| {
                if let Some(t) = t {
                    imgs_in_mats.insert(tex_img(t));
                }
            };
            add(pbr.base_color_texture().map(|t| t.texture()));
            add(pbr.metallic_roughness_texture().map(|t| t.texture()));
            add(m.normal_texture().map(|t| t.texture()));
            add(m.occlusion_texture().map(|t| t.texture()));
            add(m.emissive_texture().map(|t| t.texture()));
        }
        // extension textures (clearcoat, transmission, specular, ...): scan the raw JSON
        for m in doc.as_json().materials.iter() {
            if let Some(ext) = &m.extensions {
                let v = serde_json::to_value(ext).unwrap_or_default();
                collect_tex(&v, &doc, &mut imgs_in_mats);
            }
        }
        let n_materials = doc.materials().count();
        let baseline = import_doc(
            &doc,
            &ImportOpts {
                asset_ref: path.to_string_lossy().into_owned(),
                extras: None,
                base: path.parent().map(Path::to_path_buf),
                name: None,
            },
        )
        .ok()
        .map(|i| i.scene);
        Ok(GlbInfo {
            path: path.to_path_buf(),
            names,
            kind,
            parent,
            node_mesh,
            prims,
            imgs_in_mats,
            n_materials,
            baseline,
            by_name,
            doc,
        })
    }

    /// Node index by name.
    pub fn node(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    /// Resolve an asset `#fragment`.
    pub fn frag(&self, frag: &str) -> Option<Frag> {
        resolve(&self.doc, frag).ok()
    }

    /// Animation index of `anim:` fragments.
    pub fn anim(&self, frag: &str) -> Option<usize> {
        match self.frag(frag) {
            Some(Frag::Anim(i)) => Some(i),
            _ => None,
        }
    }
}

fn collect_tex(v: &serde_json::Value, doc: &gltf::Document, out: &mut HashSet<usize>) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, x) in m {
                if k.ends_with("Texture") {
                    if let Some(i) = x.get("index").and_then(|i| i.as_u64()) {
                        if let Some(t) = doc.textures().nth(i as usize) {
                            out.insert(t.source().index());
                        }
                    }
                }
                collect_tex(x, doc, out);
            }
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| collect_tex(x, doc, out)),
        _ => {}
    }
}

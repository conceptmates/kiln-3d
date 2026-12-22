//! Adding parts to a kiln-ir scene: one [`kiln_ir::Tx`] that creates any missing slot materials, a mesh that
//! references the part GLB (`assets/parts/<part>-<hash>.glb#mesh:@0`, one IR material per GLB primitive =
//! slot) and the object, and commits (new rev, one `ChangeSet`).
//!
//! Workaround for a missing IR feature: the part identity rides in the mesh's `extras`
//! (`{"part": "table?d=0.6&...", "slots": ["top", "legs"]}`), since kiln-ir has no `part:` mesh source yet.
use crate::{ensure_glb, find, params, PartError};
use kiln_ir::{
    AssetRef, ChangeSet, Extras, Id, Index, Kind, Material, Mesh, MeshInst, MeshSrc, ObjKind,
    Object, Scene, Transform,
};
use serde_json::json;
use std::path::Path;

/// Where and how to add a part.
#[derive(Clone, Debug, PartialEq)]
pub struct AddOpts {
    /// Object name (default: the part name, made unique).
    pub name: Option<String>,
    /// Position in metres.
    pub pos: [f32; 3],
    /// Rotation, Euler XYZ in degrees.
    pub rot_deg: [f32; 3],
    pub scale: [f32; 3],
    /// Slot -> existing IR material name. Unmapped slots get (or reuse) a default material `<part>_<slot>`.
    pub mats: Vec<(String, String)>,
    /// Parent object name.
    pub parent: Option<String>,
}

impl Default for AddOpts {
    fn default() -> Self {
        AddOpts {
            name: None,
            pos: [0.0; 3],
            rot_deg: [0.0; 3],
            scale: [1.0; 3],
            mats: Vec::new(),
            parent: None,
        }
    }
}

/// What [`add_part`] did.
#[derive(Clone, Debug, PartialEq)]
pub struct Added {
    pub object: Id,
    pub name: String,
    pub mesh: Id,
    pub mesh_name: String,
    /// An identical mesh (same GLB and materials) was already in the scene and is shared.
    pub mesh_reused: bool,
    /// GLB path relative to the project.
    pub glb: String,
    /// The GLB already existed.
    pub glb_cached: bool,
    /// Slot -> material name, in primitive order.
    pub slot_mats: Vec<(String, String)>,
    /// Default materials this call created.
    pub mats_created: Vec<String>,
    /// For metarigs ([`crate::rigs`]): (rig part, landmark count, control count); no mesh then.
    pub rig: Option<(String, usize, usize)>,
    pub changes: ChangeSet,
}

impl Added {
    /// One compact line for agents.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let dir = std::env::temp_dir().join(format!("kp-sum-{}", std::process::id()));
    /// let a = kiln_parts::add_part(&mut s, &dir, "cube", &[], &Default::default()).unwrap();
    /// assert!(a.summary(s.rev).starts_with("added cube"));
    /// std::fs::remove_dir_all(&dir).ok();
    /// ```
    pub fn summary(&self, rev: u64) -> String {
        if let Some((part, lms, ctls)) = &self.rig {
            return format!(
                "added {} rev={rev} rig={part} landmarks={lms} controls={ctls} (move <name>.<landmark>, then fit/bind)",
                self.name
            );
        }
        format!(
            "added {} rev={} mesh={}{} glb={}{} mats={}",
            self.name,
            rev,
            self.mesh_name,
            if self.mesh_reused { "(shared)" } else { "" },
            self.glb,
            if self.glb_cached { "(cached)" } else { "" },
            self.slot_mats
                .iter()
                .map(|(s, m)| format!("{s}:{m}"))
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}

fn find_id(s: &Scene, kind: Kind, name: &str) -> Option<Id> {
    let idx: Index = s.index();
    idx.find(kind, name)
}

fn unique(s: &Scene, kind: Kind, base: &str) -> String {
    if find_id(s, kind, base).is_none() {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base}_{i}"))
        .find(|n| find_id(s, kind, n).is_none())
        .unwrap_or_else(|| base.to_string())
}

/// IR material for a slot's default look (sRGB -> linear).
///
/// ```
/// let slot = kiln_parts::find("table").unwrap().slots[0];
/// let m = kiln_parts::scene::slot_material(&slot, "table_top");
/// assert_eq!(m.name, "table_top");
/// ```
pub fn slot_material(slot: &crate::Slot, name: &str) -> Material {
    let mut m = Material::new(Id(0), name);
    // Linear values rounded to 3 decimals keep the `.kiln` text short (agents read it).
    let r3 = |x: f32| (x * 1000.0).round() / 1000.0;
    let l = slot.color.map(|c| r3(crate::build::srgb_to_linear(c)));
    m.base = [l[0], l[1], l[2], 1.0];
    m.rough = slot.rough;
    m.metal = slot.metal;
    m.transmission = slot.transmission;
    if slot.emit > 0.0 {
        m.emit = l;
        m.emit_strength = slot.emit;
    }
    m
}

fn scene_err(i: impl std::fmt::Display) -> PartError {
    PartError::new("scene", i.to_string(), "")
}

/// Add a part to `scene` as one transaction. `project` is the directory the scene's asset paths are
/// relative to (the `.kiln` file's directory); the GLB is written there if missing.
///
/// ```
/// let mut s = kiln_ir::Scene::new("demo");
/// let dir = std::env::temp_dir().join(format!("kp-add-{}", std::process::id()));
/// let o = kiln_parts::AddOpts { name: Some("Table".into()), pos: [1.0, 0.0, 0.0], ..Default::default() };
/// let a = kiln_parts::add_part(&mut s, &dir, "table", &[("w".into(), "1.4".into())], &o).unwrap();
/// assert_eq!(s.rev, 1);
/// assert_eq!(s.object(a.object).unwrap().name, "Table");
/// assert_eq!(s.mesh(a.mesh).unwrap().mats.len(), 2);
/// assert!(s.mesh(a.mesh).unwrap().extras.get("solid").is_none());
/// // open overlapping shells say so, for booleans to refuse
/// let b = kiln_parts::add_part(&mut s, &dir, "sofa", &[], &Default::default()).unwrap();
/// assert_eq!(s.mesh(b.mesh).unwrap().extras["solid"], false);
/// std::fs::remove_dir_all(&dir).ok();
/// ```
pub fn add_part(
    scene: &mut Scene,
    project: &Path,
    part: &str,
    kv: &[(String, String)],
    opts: &AddOpts,
) -> Result<Added, PartError> {
    if let Some(t) = crate::rigs::find_rig(part) {
        return crate::rigs::add_rig(scene, t, kv, opts);
    }
    let def = find(part)?;
    let p = params::resolve(def.name, def.params, kv)?;
    // Validate names before touching the disk.
    for (slot, _) in &opts.mats {
        if !def.slots.iter().any(|s| s.name == slot) {
            return Err(PartError::new(
                "unknown_slot",
                format!("{} has no slot '{slot}'", def.name),
                format!(
                    "slots: {}",
                    def.slots
                        .iter()
                        .map(|s| s.name)
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
            ));
        }
    }
    for (_, m) in &opts.mats {
        if find_id(scene, Kind::Material, m).is_none() {
            let have: Vec<&str> = scene
                .materials
                .iter()
                .take(20)
                .map(|m| m.name.as_str())
                .collect();
            return Err(PartError::new(
                "unknown_material",
                format!("no material '{m}' in the scene"),
                format!(
                    "declare it first (`mat {m} base=...`); have: {}",
                    have.join(" ")
                ),
            ));
        }
    }
    if let Some(n) = &opts.name {
        if find_id(scene, Kind::Object, n).is_some() {
            return Err(PartError::new(
                "name_taken",
                format!("object '{n}' already exists"),
                "pick another --name, or omit it for an automatic one",
            ));
        }
    }
    let parent = match &opts.parent {
        Some(pn) => Some(
            find_id(scene, Kind::Object, pn)
                .ok_or_else(|| PartError::new("unknown_parent", format!("no object '{pn}'"), ""))?,
        ),
        None => None,
    };
    let ens = ensure_glb(project, def, &p)?;

    let mut slot_mats = Vec::new();
    let mut to_create = Vec::new();
    for slot in &ens.slots {
        let mapped = opts
            .mats
            .iter()
            .find(|(s, _)| s == slot)
            .map(|(_, m)| m.clone());
        let name = mapped.unwrap_or_else(|| format!("{}_{slot}", def.name));
        if find_id(scene, Kind::Material, &name).is_none() && !to_create.contains(&name) {
            to_create.push(name.clone());
        }
        slot_mats.push((slot.clone(), name));
    }
    let src = MeshSrc::Ref(AssetRef {
        file: ens.rel.clone(),
        frag: "mesh:@0".into(),
    });
    let obj_name = opts
        .name
        .clone()
        .unwrap_or_else(|| unique(scene, Kind::Object, def.name));
    let key = crate::part_key(def, &p);
    let hash = crate::part_hash(def, &p);

    let mut tx = scene.begin();
    let mut mats_created = Vec::new();
    for name in &to_create {
        let slot_name = slot_mats
            .iter()
            .find(|(_, m)| m == name)
            .map(|(s, _)| s.as_str())
            .unwrap_or("body");
        let slot = def
            .slots
            .iter()
            .find(|s| s.name == slot_name)
            .copied()
            .unwrap_or(def.slots[0]);
        tx.add_material(slot_material(&slot, name))
            .map_err(scene_err)?;
        mats_created.push(name.clone());
    }
    let mat_ids: Vec<Id> = slot_mats
        .iter()
        .map(|(_, m)| find_id(tx.get(), Kind::Material, m).unwrap_or(Id(0)))
        .collect();
    let existing = tx
        .get()
        .meshes
        .iter()
        .find(|m| m.src == src && m.mats == mat_ids)
        .map(|m| (m.id, m.name.clone()));
    let (mesh_id, mesh_name, reused) = match existing {
        Some((id, n)) => (id, n, true),
        None => {
            let base = format!("part_{}_{}", def.name, &hash[..8]);
            let mname = unique(tx.get(), Kind::Mesh, &base);
            let mut extras = Extras::new();
            extras.insert("part".into(), json!(key));
            extras.insert("slots".into(), json!(ens.slots));
            // open overlapping shells (room parts): booleans must refuse this mesh
            if !def.solid {
                extras.insert("solid".into(), json!(false));
            }
            let id = tx
                .add_mesh(Mesh {
                    id: Id(0),
                    name: mname.clone(),
                    src: src.clone(),
                    mats: mat_ids,
                    targets: vec![],
                    extras,
                })
                .map_err(scene_err)?;
            (id, mname, false)
        }
    };
    let mut o = Object::new(Id(0), &obj_name);
    o.parent = parent;
    // Provenance (kiln-ir `Object.src`): the part GLB's only node.
    o.src = Some(AssetRef {
        file: ens.rel.clone(),
        frag: "node:@0".into(),
    });
    o.xf = Transform {
        pos: opts.pos,
        rot: opts.rot_deg.map(|d| d.to_radians()),
        scale: opts.scale,
    };
    o.kind = ObjKind::Mesh(MeshInst {
        mesh: mesh_id,
        skin: None,
        morph: vec![],
        outline: None,
    });
    let oid = tx.add_object(o).map_err(scene_err)?;
    let changes = tx.commit().map_err(|v| {
        scene_err(
            v.iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join("; "),
        )
    })?;
    Ok(Added {
        object: oid,
        name: obj_name,
        mesh: mesh_id,
        mesh_name,
        mesh_reused: reused,
        glb: ens.rel,
        glb_cached: ens.cached,
        slot_mats,
        mats_created,
        rig: None,
        changes,
    })
}

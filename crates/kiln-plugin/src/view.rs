//! The read-only scene view an operator receives (JSON, ABI 1).
//!
//! ```json
//! {"abi":1,"scene":"product_pbr","rev":3,"full":true,"sel":["Bottle"],
//!  "objects":[{"id":12,"name":"Bottle","type":"mesh","mesh":"Bottle","pos":[-0.35,0.55,0.9],
//!              "rot":[0,0,0],"scale":[1,1,1],"bbox":[-0.4,0.5,0.9,-0.3,0.6,1.2]}],
//!  "materials":["brushed_metal"],"meshes":["Bottle"]}
//! ```
//! Units are the IR's: metres, radians (XYZ Euler), Z-up. `bbox` is the world AABB
//! `[minx,miny,minz,maxx,maxy,maxz]` of visible mesh objects. Without `scene.read` the view holds
//! only the selected objects (`full:false`) and no material/mesh lists.
use kiln_ir::{Id, Kind, ObjKind, Scene};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

/// World AABBs of mesh objects, `[minx,miny,minz,maxx,maxy,maxz]`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bounds {
    pub bb: HashMap<Id, [f32; 6]>,
    /// Mesh load problems (missing glb, ...), one line each.
    pub warnings: Vec<String>,
}

impl Bounds {
    /// Compute world bounds at frame 0 (rest pose) with kiln-oracle; `dir` resolves asset refs.
    ///
    /// ```
    /// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj A mesh=box pos=0,0,0.5\n").unwrap();
    /// let b = kiln_plugin::Bounds::compute(&s, std::path::Path::new("."));
    /// let id = s.find(kiln_ir::Kind::Object, "A").unwrap();
    /// assert_eq!(b.bb[&id], [-0.5, -0.5, 0.0, 0.5, 0.5, 1.0]);
    /// ```
    pub fn compute(scene: &Scene, dir: &Path) -> Bounds {
        let anim = kiln_oracle::Anim::default();
        let mut cache = kiln_oracle::MeshCache::new(dir);
        let geo = kiln_oracle::Geo::build(scene, &anim, &mut cache, 0);
        let bb = geo
            .insts
            .iter()
            .filter(|i| !i.bb.is_empty())
            .map(|i| {
                let (a, b) = (i.bb.min, i.bb.max);
                (i.id, [a[0], a[1], a[2], b[0], b[1], b[2]])
            })
            .collect();
        Bounds {
            bb,
            warnings: geo.warnings,
        }
    }
}

/// Shortest decimal that round-trips the f32 (keeps views small: 0.9, not 0.8999999761581421).
pub(crate) fn num(x: f32) -> Value {
    if !x.is_finite() {
        return Value::Null;
    }
    let v: f64 = x.to_string().parse().unwrap_or(x as f64);
    if v.fract() == 0.0 && v.abs() < 1e15 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

fn vec3(v: [f32; 3]) -> Value {
    Value::Array(v.iter().map(|&x| num(x)).collect())
}

/// Object type word used in views.
pub(crate) fn type_word(k: &ObjKind) -> &'static str {
    match k {
        ObjKind::Empty => "empty",
        ObjKind::Mesh(_) => "mesh",
        ObjKind::Light(_) => "light",
        ObjKind::Camera(_) => "camera",
    }
}

/// Build the view JSON. `sel` are selected object ids; `full` = the plugin has `scene.read`.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj A mesh=box\nobj B mesh=box pos=2,0,0\n").unwrap();
/// let a = s.find(kiln_ir::Kind::Object, "A").unwrap();
/// let b = kiln_plugin::Bounds::compute(&s, std::path::Path::new("."));
/// let v = kiln_plugin::build_view(&s, &b, &[a], false);
/// assert_eq!(v["objects"].as_array().unwrap().len(), 1);
/// assert_eq!(v["sel"][0], "A");
/// let v = kiln_plugin::build_view(&s, &b, &[a], true);
/// assert_eq!(v["objects"][1]["pos"], serde_json::json!([2, 0, 0]));
/// ```
pub fn build_view(scene: &Scene, bounds: &Bounds, sel: &[Id], full: bool) -> Value {
    let names: HashMap<Id, &str> = scene
        .objects
        .iter()
        .map(|o| (o.id, o.name.as_str()))
        .collect();
    let mut objects = vec![];
    for o in &scene.objects {
        if !full && !sel.contains(&o.id) {
            continue;
        }
        let mut m = serde_json::Map::new();
        m.insert("id".into(), json!(o.id.0));
        m.insert("name".into(), json!(o.name));
        m.insert("type".into(), json!(type_word(&o.kind)));
        if let ObjKind::Mesh(mi) = &o.kind {
            if let Some(mesh) = scene.mesh(mi.mesh) {
                m.insert("mesh".into(), json!(mesh.name));
            }
        }
        if let Some(p) = o.parent.and_then(|p| names.get(&p)) {
            m.insert("parent".into(), json!(p));
        }
        m.insert("pos".into(), vec3(o.xf.pos));
        m.insert("rot".into(), vec3(o.xf.rot));
        m.insert("scale".into(), vec3(o.xf.scale));
        if let Some(b) = bounds.bb.get(&o.id) {
            m.insert(
                "bbox".into(),
                Value::Array(b.iter().map(|&x| num(x)).collect()),
            );
        }
        if !o.tags.is_empty() {
            m.insert("tags".into(), json!(o.tags));
        }
        if !o.visible {
            m.insert("hidden".into(), json!(true));
        }
        objects.push(Value::Object(m));
    }
    let sel_names: Vec<&str> = sel.iter().filter_map(|i| names.get(i).copied()).collect();
    let mut v = json!({
        "abi": crate::ABI_VERSION,
        "scene": scene.name,
        "rev": scene.rev,
        "full": full,
        "sel": sel_names,
        "objects": objects,
    });
    if full {
        v["materials"] = json!(scene
            .entities(Kind::Material)
            .map(|(_, n)| n)
            .collect::<Vec<_>>());
        v["meshes"] = json!(scene
            .entities(Kind::Mesh)
            .map(|(_, n)| n)
            .collect::<Vec<_>>());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short() {
        assert_eq!(num(0.9).to_string(), "0.9");
        assert_eq!(num(2.0).to_string(), "2");
        assert_eq!(num(f32::NAN), Value::Null);
    }

    #[test]
    fn full_view_lists_materials_and_hidden_flags() {
        let s = kiln_lang::parse(
            "kiln 1\nscene s\nmat red base=1,0,0\nmesh box cube size=1 mat=red\nobj A mesh=box hide=true\nobj Child parent=A tags=x\n",
        )
        .unwrap();
        let v = build_view(&s, &Bounds::default(), &[], true);
        assert_eq!(v["materials"], json!(["red"]));
        assert_eq!(v["objects"][0]["hidden"], true);
        assert_eq!(v["objects"][1]["parent"], "A");
        assert_eq!(v["objects"][1]["tags"], json!(["x"]));
        assert_eq!(v["sel"], json!([]));
    }
}

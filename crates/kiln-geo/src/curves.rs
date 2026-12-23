//! The shapes of `kiln-curves` (`curve`, `lathe`, `loft`, `text`, `svg`) as the mesh of their object.
use crate::eval::inverse;
use crate::geom::{xform, M4, IDENT};
use crate::lower::{Source, Stat};
use kiln_curves::{build, World};
use kiln_ir::{GeoGraph, GeoNode, Id, Material, MeshData, MeshInst, MeshSrc, ObjKind, Object, PrimData, Scene};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;

/// Is this a recipe of `kiln-curves`?
pub fn is(recipe: &str) -> bool {
    kiln_curves::RECIPES.contains(&recipe)
}

/// The names of a recipe's keys.
pub fn keys(recipe: &str) -> &'static [&'static str] {
    static K: LazyLock<HashMap<&str, Vec<&str>>> =
        LazyLock::new(|| kiln_curves::RECIPES.iter().map(|r| (*r, kiln_curves::keys(r).iter().map(|k| k.0).collect())).collect());
    K.get(recipe).map_or(&[], |v| &v[..])
}

/// The one node of a graph that is such a shape.
pub fn of(g: &GeoGraph) -> Option<&GeoNode> {
    match &g.nodes[..] {
        [n] if is(&n.kind) => Some(n),
        _ => None,
    }
}

fn join(parts: impl Iterator<Item = PrimData>) -> PrimData {
    let mut o = PrimData { mode: 4, ..Default::default() };
    for p in parts {
        let first = o.positions.len() as u32;
        o.positions.extend(p.positions);
        o.normals.extend(p.normals);
        o.uv0.extend(p.uv0);
        o.indices.extend(p.indices.iter().map(|i| i + first));
    }
    o
}

/// Put the shape of `n` on `host` in `out`. Colours of the shape become materials, unless the object has one.
pub(crate) fn lower(
    s: &Scene,
    out: &mut Scene,
    host: &Object,
    n: &GeoNode,
    world: &crate::quick::Map<Id, M4>,
    load: &mut dyn Source,
    mesh_name: String,
) -> Stat {
    let mut st = Stat { obj: host.name.clone(), ..Default::default() };
    let own = match &host.kind {
        ObjKind::Mesh(m) => s.meshes.iter().find(|x| x.id == m.mesh).and_then(|m| m.mats.first().copied()),
        _ => None,
    };
    let here = inverse(world.get(&host.id).unwrap_or(&IDENT));
    let load = RefCell::new(load);
    let w = World {
        object: &|name| {
            let o = s.objects.iter().find(|o| o.name == name)?;
            let m = world.get(&o.id)?;
            Some(xform(&here, [m[3][0], m[3][1], m[3][2]]).map(f64::from))
        },
        file: &|f| load.borrow_mut().file(f),
    };
    let Some(o) = out.objects.iter_mut().position(|o| o.id == host.id) else { return st };
    out.objects[o].geo = None;
    let made = match build(n, &w) {
        Ok(m) => m,
        Err(e) => {
            st.err = Some(e);
            return st;
        }
    };
    st.note = made.notes.join("; ");
    let plain = own.is_some() || !host.mats.is_empty() || made.parts.iter().all(|p| p.color.is_none());
    let mut mats: Vec<Id> = own.into_iter().collect();
    let prims = if plain {
        vec![join(made.parts.into_iter().map(|p| p.prim))]
    } else {
        for (i, p) in made.parts.iter().enumerate() {
            let c = p.color.unwrap_or([0.8; 3]);
            let mut m = Material::new(Id(out.next_id), &format!("{}.color{i}", host.name));
            m.base = [c[0], c[1], c[2], 1.0];
            mats.push(m.id);
            out.next_id += 1;
            out.materials.push(m);
        }
        made.parts.into_iter().map(|p| p.prim).collect()
    };
    st.verts = prims.iter().map(|p| p.positions.len()).sum();
    st.faces = prims.iter().map(|p| p.indices.len() / 3).sum();
    let id = Id(out.next_id);
    out.next_id += 1;
    out.meshes.push(kiln_ir::Mesh {
        id,
        name: mesh_name,
        src: MeshSrc::Inline(Box::new(MeshData { prims })),
        mats,
        targets: vec![],
        extras: Default::default(),
    });
    let outline = match &host.kind {
        ObjKind::Mesh(m) => m.outline.clone(),
        _ => None,
    };
    out.objects[o].kind = ObjKind::Mesh(MeshInst { mesh: id, skin: None, morph: vec![], outline });
    st
}

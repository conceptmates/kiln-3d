//! Scene lowering: evaluate every object's `geo` graph and write the result back as plain IR, so
//! renderers, exporters and oracles that know nothing about geo see it:
//! - realized geometry becomes an inline mesh on the host object;
//! - each instance becomes a child object whose mesh is the *shared* instanced mesh id (an
//!   object's own mesh, or one inline mesh per generated geometry), so renderers that build one
//!   BLAS per mesh instance it rather than copying it.
use crate::eval::{eval, Env};
use crate::geom::*;
use kiln_ir::math::{euler_to_quat, mat4_decompose, mat4_mul, quat_to_euler, trs_to_mat4};
use kiln_ir::{Id, MeshData, MeshInst, MeshSrc, ObjKind, Object, PrimData, Scene};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

/// What one graph produced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stat {
    pub obj: String,
    pub verts: usize,
    pub faces: usize,
    pub points: usize,
    pub curves: usize,
    pub instances: usize,
    pub ms: f64,
    pub err: Option<String>,
}

/// Any object carries a graph.
pub fn has_geo(s: &Scene) -> bool {
    s.objects.iter().any(|o| o.geo.is_some())
}

/// Mesh data (triangles, Z-up) to a polygon mesh with corner normals.
pub fn from_data(d: &MeshData) -> Mesh {
    let mut m = Mesh::default();
    let mut cn = vec![];
    for p in &d.prims {
        let base = m.pos.len() as u32;
        m.pos.extend_from_slice(&p.positions);
        if p.mode != 4 {
            continue;
        }
        let n = p.positions.len() as u32;
        let idx: Vec<u32> = if p.indices.is_empty() {
            (0..n).collect()
        } else {
            p.indices.clone()
        };
        for t in idx.as_chunks::<3>().0 {
            if t.iter().all(|&k| k < n) {
                m.push_face(&[base + t[0], base + t[1], base + t[2]]);
                for &k in t {
                    cn.push(
                        p.normals
                            .get(k as usize)
                            .copied()
                            .unwrap_or([0.0, 0.0, 1.0]),
                    );
                }
            }
        }
    }
    if cn.len() == m.corner_verts.len() && !cn.is_empty() {
        m.corner_normals = Some(cn);
    }
    m
}

/// Polygon mesh to one triangle primitive (vertices per corner, so flat faces keep their normals).
pub fn to_data(m: &Mesh) -> MeshData {
    let cn = m
        .corner_normals
        .clone()
        .unwrap_or_else(|| m.corner_normals_flat());
    let mut p = PrimData::default();
    for t in m.corner_tris() {
        for c in t {
            p.indices.push(p.positions.len() as u32);
            p.positions.push(m.pos[m.corner_verts[c as usize] as usize]);
            p.normals.push(cn[c as usize]);
        }
    }
    MeshData { prims: vec![p] }
}

fn to_m4(w: &kiln_ir::math::Mat4) -> M4 {
    let mut m = IDENT;
    for (c, col) in m.iter_mut().enumerate() {
        for (r, v) in col.iter_mut().enumerate() {
            *v = w[r][c] as f32;
        }
    }
    m
}

fn from_m4(m: &M4) -> kiln_ir::math::Mat4 {
    let mut w = kiln_ir::math::IDENTITY;
    for (r, row) in w.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = m[c][r] as f64;
        }
    }
    w
}

/// Object-to-world of every object (rest transforms, parent chains).
pub fn worlds(s: &Scene) -> HashMap<Id, M4> {
    let by: HashMap<Id, &Object> = s.objects.iter().map(|o| (o.id, o)).collect();
    let mut out: HashMap<Id, kiln_ir::math::Mat4> = HashMap::new();
    fn go(
        id: Id,
        by: &HashMap<Id, &Object>,
        out: &mut HashMap<Id, kiln_ir::math::Mat4>,
        depth: usize,
    ) -> kiln_ir::math::Mat4 {
        if let Some(m) = out.get(&id) {
            return *m;
        }
        let Some(o) = by.get(&id) else {
            return kiln_ir::math::IDENTITY;
        };
        let x = &o.xf;
        let local = trs_to_mat4(
            x.pos.map(f64::from),
            euler_to_quat(x.rot.map(f64::from)),
            x.scale.map(f64::from),
        );
        let w = match o.parent {
            Some(p) if depth < 64 => mat4_mul(&go(p, by, out, depth + 1), &local),
            _ => local,
        };
        out.insert(id, w);
        w
    }
    for o in &s.objects {
        go(o.id, &by, &mut out, 0);
    }
    out.iter().map(|(k, v)| (*k, to_m4(v))).collect()
}

/// Evaluate every graph in `s` and return the lowered scene plus what each produced. `load`
/// gives a mesh's data (Z-up), e.g. `kiln_io::load::mesh_data` / `kiln_io::prim::build`.
/// A graph that fails leaves its host as it was (minus the graph) and reports `err`.
pub fn lower(
    s: &Scene,
    load: &mut dyn FnMut(&kiln_ir::Mesh) -> Option<MeshData>,
) -> (Scene, Vec<Stat>) {
    if !has_geo(s) {
        return (s.clone(), vec![]);
    }
    let world = worlds(s);
    // meshes every graph may read
    let mut cache: HashMap<Id, Arc<Mesh>> = HashMap::new();
    let mut wanted: HashSet<Id> = HashSet::new();
    let mesh_of = |o: &Object| match &o.kind {
        ObjKind::Mesh(mi) => Some(mi.mesh),
        _ => None,
    };
    for o in s.objects.iter().filter(|o| o.geo.is_some()) {
        if let Some(m) = mesh_of(o) {
            wanted.insert(m);
        }
        for n in &o.geo.as_ref().expect("geo").nodes {
            if let Some(kiln_ir::GeoArg::Text(name)) = n.arg("obj") {
                if let Some(t) = s.objects.iter().find(|x| &x.name == name) {
                    if let Some(m) = mesh_of(t) {
                        wanted.insert(m);
                    }
                }
            }
        }
    }
    for me in &s.meshes {
        if wanted.contains(&me.id) {
            if let Some(d) = load(me) {
                cache.insert(me.id, Arc::new(from_data(&d)));
            }
        }
    }
    let lookup = |name: &str| -> Option<(Arc<Mesh>, M4)> {
        let o = s.objects.iter().find(|o| o.name == name)?;
        let m = cache.get(&mesh_of(o)?)?.clone();
        Some((m, world.get(&o.id).copied().unwrap_or(IDENT)))
    };
    let mut out = s.clone();
    let mut stats = vec![];
    let mut names: HashSet<String> = s.objects.iter().map(|o| o.name.clone()).collect();
    let mut mesh_names: HashSet<String> = s.meshes.iter().map(|m| m.name.clone()).collect();
    let uniq = |set: &mut HashSet<String>, base: String| -> String {
        let mut n = base.clone();
        let mut k = 1;
        while set.contains(&n) {
            n = format!("{base}.{k:03}");
            k += 1;
        }
        set.insert(n.clone());
        n
    };
    for host in s.objects.iter().filter(|o| o.geo.is_some()) {
        let g = host.geo.as_ref().expect("geo");
        let t0 = Instant::now();
        let host_mesh = mesh_of(host).and_then(|m| cache.get(&m).cloned());
        let env = Env {
            host: host_mesh,
            host_world: world.get(&host.id).copied().unwrap_or(IDENT),
            object: &lookup,
        };
        let r = eval(g, &env);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let hi = out
            .objects
            .iter()
            .position(|o| o.id == host.id)
            .expect("host");
        out.objects[hi].geo = None;
        let mut st = Stat {
            obj: host.name.clone(),
            ms,
            ..Default::default()
        };
        let geo = match r {
            Ok(x) => x,
            Err(e) => {
                st.err = Some(e.to_string());
                stats.push(st);
                continue;
            }
        };
        let host_mats: Vec<Id> = mesh_of(host)
            .and_then(|m| s.meshes.iter().find(|x| x.id == m))
            .map(|m| m.mats.clone())
            .unwrap_or_default();
        st.points = geo.points.as_ref().map_or(0, |p| p.pos.len());
        st.curves = geo.curves.as_ref().map_or(0, |c| c.curves.len());
        // realized part
        let face_mesh = geo.mesh.as_ref().filter(|m| m.faces() > 0);
        if let Some(m) = face_mesh {
            st.verts = m.pos.len();
            st.faces = m.faces();
            let id = Id(out.next_id);
            out.next_id += 1;
            let mut me = kiln_ir::Mesh {
                id,
                name: uniq(&mut mesh_names, format!("{}.geo", host.name)),
                src: MeshSrc::Inline(Box::new(to_data(m))),
                mats: host_mats.clone(),
                targets: vec![],
                extras: Default::default(),
            };
            me.mats.truncate(1);
            out.meshes.push(me);
            let outline = match &host.kind {
                ObjKind::Mesh(mi) => mi.outline.clone(),
                _ => None,
            };
            out.objects[hi].kind = ObjKind::Mesh(MeshInst {
                mesh: id,
                skin: None,
                morph: vec![],
                outline,
            });
        } else if matches!(host.kind, ObjKind::Mesh(_)) {
            out.objects[hi].kind = ObjKind::Empty;
        }
        // instances, flattened
        let mut flat: Vec<(M4, Target)> = vec![];
        if let Some(i) = &geo.inst {
            walk(i, &IDENT, &mut flat, 0);
        }
        let mut inline: HashMap<usize, Id> = HashMap::new();
        for (k, (m, t)) in flat.iter().enumerate() {
            let (mesh, mats) = match t {
                Target::Object(name) => {
                    let Some(src) = s.objects.iter().find(|o| &o.name == name) else {
                        continue;
                    };
                    let Some(mid) = mesh_of(src) else {
                        continue;
                    };
                    (mid, src.mats.clone())
                }
                Target::Geo(gm) => {
                    let key = Arc::as_ptr(gm) as *const () as usize;
                    let id = match inline.get(&key) {
                        Some(id) => *id,
                        None => {
                            let Some(mm) = gm.mesh.as_ref().filter(|m| m.faces() > 0) else {
                                continue;
                            };
                            let id = Id(out.next_id);
                            out.next_id += 1;
                            let mut mats = host_mats.clone();
                            mats.truncate(1);
                            out.meshes.push(kiln_ir::Mesh {
                                id,
                                name: uniq(&mut mesh_names, format!("{}.inst", host.name)),
                                src: MeshSrc::Inline(Box::new(to_data(mm))),
                                mats,
                                targets: vec![],
                                extras: Default::default(),
                            });
                            inline.insert(key, id);
                            id
                        }
                    };
                    (id, vec![])
                }
            };
            let (t, q, sc) = mat4_decompose(&from_m4(m));
            let e = quat_to_euler(q);
            let id = Id(out.next_id);
            out.next_id += 1;
            let mut o = Object::new(id, &uniq(&mut names, format!("{}.{k}", host.name)));
            o.parent = Some(host.id);
            o.xf.pos = t.map(|v| v as f32);
            o.xf.rot = e.map(|v| v as f32);
            o.xf.scale = sc.map(|v| v as f32);
            o.visible = host.visible;
            o.shadow = host.shadow;
            o.camera = host.camera;
            o.mats = mats;
            o.tags = vec!["geo".into()];
            o.kind = ObjKind::Mesh(MeshInst {
                mesh,
                skin: None,
                morph: vec![],
                outline: None,
            });
            out.objects.push(o);
            st.instances += 1;
        }
        stats.push(st);
    }
    (out, stats)
}

#[derive(Clone, Debug)]
enum Target {
    Object(String),
    Geo(Arc<Geometry>),
}

fn walk(i: &Instances, parent: &M4, out: &mut Vec<(M4, Target)>, depth: usize) {
    if depth > 16 {
        return;
    }
    for k in 0..i.len() {
        let m = mmul(parent, &i.xf[k]);
        match &i.refs[i.refi[k] as usize] {
            InstRef::Object(n) => out.push((m, Target::Object(n.clone()))),
            InstRef::Geo(g) => {
                if g.mesh.as_ref().is_some_and(|x| x.faces() > 0) {
                    out.push((m, Target::Geo(g.clone())));
                }
                if let Some(sub) = &g.inst {
                    walk(sub, &m, out, depth + 1);
                }
            }
        }
    }
}

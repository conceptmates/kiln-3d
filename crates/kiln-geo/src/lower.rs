//! Scene lowering: evaluate every object's `geo` graph and write the result back as plain IR, so
//! renderers, exporters and oracles that know nothing about geo see it:
//! - realized geometry becomes an inline mesh on the host object;
//! - each instance becomes a child object whose mesh is the *shared* instanced mesh id (an
//!   object's own mesh, or one inline mesh per generated geometry), so renderers that build one
//!   BLAS per mesh instance it rather than copying it.
use crate::quick::Map;
use crate::displace::{Dice, Eye, Height};
use crate::eval::{eval, Env};
use crate::geom::*;
use kiln_ir::math::{euler_to_quat, mat4_decompose, mat4_mul, quat_to_euler, trs_to_mat4};
use kiln_ir::strands::{self, Copies};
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
    /// Subdivision levels, on the line of a `subsurf=` object.
    pub levels: u32,
    /// The line of a `disp=` object.
    pub disp: bool,
    pub ms: f64,
    pub err: Option<String>,
    /// What was left out.
    pub note: String,
}

/// Any object carries a graph, `subsurf=`, `uv=`, `disp=` or `paint` lines (those are for kiln-io, after this crate).
pub fn has_geo(s: &Scene) -> bool {
    s.objects.iter().any(|o| {
        o.geo.is_some()
            || o.subsurf.is_some()
            || o.uv.is_some()
            || o.disp.is_some()
            || !o.paint.is_empty()
    })
}

/// Where a scene's meshes, height pictures and camera places come from (kiln-io has the real one).
pub trait Source {
    /// The folder where meshes that take long to make are kept for the next program, if there is one.
    fn store(&self) -> Option<std::path::PathBuf> {
        None
    }
    fn mesh(&mut self, m: &kiln_ir::Mesh) -> Option<MeshData>;
    /// Height (0 to 1) from the source of a `disp=`, and a number that changes with it.
    fn height(&mut self, s: &Scene, src: &str) -> Result<(Box<Height>, u64), String> {
        let _ = s;
        Err(format!("disp={src}: no pictures here"))
    }
    /// `disp=bump`: the height in metres that the materials of object `on` give, `data` being its mesh.
    fn bump(&mut self, s: &Scene, on: Id, data: &MeshData) -> Result<(Box<Height>, u64), String> {
        let _ = (s, on, data);
        Err("disp=bump: no materials here".into())
    }
    /// The same for `relief`: how high, 0 to 1, the graphs of the object's materials say the relief of their `height_tex=` is.
    fn relief(&mut self, s: &Scene, on: Id, data: &MeshData) -> Result<(Box<Height>, u64), String> {
        let _ = (s, on, data);
        Err("no materials here".into())
    }
    /// A grey picture.
    fn picture(&mut self, file: &str) -> Result<Arc<crate::displace::Grey>, String> {
        Err(format!("{file}: no pictures here"))
    }
    /// The bytes of a file; `font:NAME` is a font, `font:` the usual one.
    fn file(&mut self, name: &str) -> Result<Vec<u8>, String> {
        Err(format!("{name}: no files here"))
    }
    /// Where the camera is during the shots, as seen from object `on` at rest.
    fn eyes(&mut self, s: &Scene, on: Id) -> Vec<Eye> {
        let _ = (s, on);
        vec![]
    }
    /// The box around each object in the world.
    fn boxes(&mut self, s: &Scene) -> Vec<(Id, [V3; 2])> {
        let _ = s;
        vec![]
    }
    /// Objects that clips move.
    fn moves(&mut self, s: &Scene) -> HashSet<Id> {
        let _ = s;
        HashSet::new()
    }
}

/// Meshes alone.
impl<F: FnMut(&kiln_ir::Mesh) -> Option<MeshData>> Source for F {
    fn mesh(&mut self, m: &kiln_ir::Mesh) -> Option<MeshData> {
        self(m)
    }
}

/// Most triangles `uv=auto` takes.
const MAX_APART: usize = 2_000_000;

/// Most triangles one `disp=` object may have.
pub const MAX_TRIS: usize = 6_000_000;

/// The `terrain` objects get their land; gives the land by object name.
fn lands(
    s: &mut Scene,
    load: &mut dyn Source,
    stats: &mut Vec<Stat>,
) -> HashMap<String, Arc<crate::terrain::Made>> {
    let mut out = HashMap::new();
    let is = |o: &Object| matches!(o.geo.as_deref(), Some(g) if g.nodes.len() == 1 && g.nodes[0].kind == "terrain");
    if !s.objects.iter().any(is) {
        return out;
    }
    let world = worlds(s);
    for i in 0..s.objects.len() {
        if !is(&s.objects[i]) {
            continue;
        }
        let t0 = Instant::now();
        let g = s.objects[i].geo.take().expect("a terrain");
        let (id, name) = (s.objects[i].id, s.objects[i].name.clone());
        let mut st = Stat {
            obj: name.clone(),
            ..Default::default()
        };
        let mut run = || -> Result<(MeshData, Arc<crate::terrain::Made>), String> {
            let set = crate::terrain::Setup::new(&g.nodes[0])?;
            let pic = set.from.as_deref().map(|f| load.picture(f)).transpose()?;
            let land = crate::terrain::made(&set, pic.as_ref());
            let w = world.get(&id).copied().unwrap_or(IDENT);
            let eyes = load.eyes(s, id);
            let d = crate::terrain::mesh(&land, set.detail, &eyes, &|p| xform(&w, p));
            Ok((d, land))
        };
        match run() {
            Err(e) => st.err = Some(e),
            Ok((d, land)) => {
                st.verts = d.prims[0].positions.len();
                st.faces = d.prims[0].indices.len() / 3;
                let mut mats = match &s.objects[i].kind {
                    ObjKind::Mesh(m) => s
                        .meshes
                        .iter()
                        .find(|x| x.id == m.mesh)
                        .map_or(vec![], |x| x.mats.clone()),
                    _ => vec![],
                };
                if mats.is_empty() && s.objects[i].mats.is_empty() {
                    // the colours of the land itself
                    let mut m = kiln_ir::Material::new(Id(s.next_id), &format!("{name}.ground"));
                    s.next_id += 1;
                    m.base = [1.0; 4];
                    m.rough = 0.92;
                    m.vertex_color = true;
                    mats.push(m.id);
                    s.materials.push(m);
                }
                let mesh = Id(s.next_id);
                s.next_id += 1;
                s.meshes.push(kiln_ir::Mesh {
                    id: mesh,
                    name: format!("{name}.land"),
                    src: MeshSrc::Inline(Box::new(d)),
                    mats,
                    targets: vec![],
                    extras: Default::default(),
                });
                s.objects[i].kind = ObjKind::Mesh(MeshInst {
                    mesh,
                    skin: None,
                    morph: vec![],
                    outline: None,
                });
                out.insert(name, land);
            }
        }
        st.ms = t0.elapsed().as_secs_f64() * 1000.0;
        stats.push(st);
    }
    out
}

/// Whether a material looks at the UVs of a mesh.
fn reads_uv(m: &kiln_ir::Material) -> bool {
    let g = m.graph.as_ref();
    !m.tex.is_empty() || g.is_some_and(|g| g.nodes.iter().any(|n| n.kind == "uv"))
}

/// New UVs for the `uv=` objects `on` picks, and a picture per metre for meshes made here that have none under a
/// material that reads them.
fn uvs(s: &mut Scene, load: &mut dyn Source, on: &dyn Fn(&Object) -> bool, stats: &mut Vec<Stat>) {
    let world = worlds(s);
    let mut made: HashMap<(Id, u64), Id> = HashMap::new();
    for i in 0..s.objects.len() {
        let o = &s.objects[i];
        let (true, ObjKind::Mesh(mi)) = (on(o), &o.kind) else {
            continue;
        };
        let (from, t0) = (mi.mesh, Instant::now());
        let Some(m) = s.mesh(from) else { continue };
        let (map, scale) = if let Some(u) = o.uv {
            let w = world.get(&o.id).copied().unwrap_or(IDENT);
            let long = |k: usize| crate::geom::len([w[k][0], w[k][1], w[k][2]]);
            (u, [0, 1, 2].map(long))
        } else {
            let bare =
                matches!(&m.src, MeshSrc::Inline(d) if d.prims.iter().all(|p| p.uv0.is_empty()));
            let used = || {
                s.obj_mats(o)
                    .iter()
                    .any(|m| s.material(*m).is_some_and(reads_uv))
            };
            if !bare || !used() {
                continue;
            }
            (kiln_ir::UvMap::Box(1.0), [1.0; 3])
        };
        let mut key = 11;
        let size = if let kiln_ir::UvMap::Box(s) = map {
            s
        } else {
            0.0
        };
        for x in scale.into_iter().chain([size]) {
            crate::subsurf::bits(&mut key, u64::from(x.to_bits()));
        }
        let id = match made.get(&(from, key)) {
            Some(id) => *id,
            None => {
                let data = match &m.src {
                    MeshSrc::Inline(d) => Some((**d).clone()),
                    _ => load.mesh(m),
                };
                let tris: usize = data
                    .iter()
                    .flat_map(|d| &d.prims)
                    .map(|p| p.indices.len() / 3)
                    .sum();
                let err = match data {
                    None => Some("its mesh could not be read".to_string()),
                    _ if map == kiln_ir::UvMap::Auto && tris > MAX_APART => Some(format!(
                        "uv=auto: {tris} triangles, the most is {MAX_APART}; uv=box has no limit"
                    )),
                    _ => None,
                };
                if err.is_some() {
                    stats.push(Stat {
                        obj: o.name.clone(),
                        err,
                        ms: t0.elapsed().as_secs_f64() * 1000.0,
                        ..Default::default()
                    });
                    s.objects[i].uv = None;
                    continue;
                }
                let data = data.unwrap_or_default();
                let make = || {
                    let d = match map {
                        kiln_ir::UvMap::Box(size) => crate::uv::boxed(&data, size, scale),
                        kiln_ir::UvMap::Auto => crate::uv::apart(&data, scale),
                    };
                    (d, 0)
                };
                let d = crate::subsurf::kept(crate::subsurf::hash(&data, key), make).0;
                let mut m = m.clone();
                m.id = Id(s.next_id);
                s.next_id += 1;
                m.name = format!("{}.uv{}", m.name, m.id.0);
                m.src = MeshSrc::Inline(Box::new((*d).clone()));
                made.insert((from, key), m.id);
                let id = m.id;
                s.meshes.push(m);
                id
            }
        };
        let o = &mut s.objects[i];
        o.uv = None;
        if let ObjKind::Mesh(mi) = &mut o.kind {
            mi.mesh = id;
        }
    }
}

/// The materials of object `i` without their `bump`: its surface has that relief now. Shared ones become its own.
fn no_bump(s: &mut Scene, i: usize, load: &mut dyn Source) -> Result<Vec<Id>, String> {
    let mut mats = s.obj_mats(&s.objects[i]);
    let others = s.objects.iter().enumerate().filter(|(k, _)| *k != i);
    let others: HashSet<Id> = others.flat_map(|(_, o)| s.obj_mats(o)).collect();
    let moves = load.moves(s);
    for id in &mut mats {
        let Some(k) = s.materials.iter().position(|m| m.id == *id) else {
            continue;
        };
        let mut m = s.materials[k].clone();
        let Some(g) = m.graph.as_mut().filter(|g| g.out("bump").is_some()) else {
            continue;
        };
        g.outs.retain(|o| o.0 != "bump");
        if g.outs.is_empty() {
            m.graph = None;
        }
        if !others.contains(id) {
            s.materials[k] = m;
            continue;
        }
        if moves.contains(id) {
            return Err(format!(
                "disp=bump: material {} is animated and other objects have it too: give this object its own",
                m.name
            ));
        }
        m.id = Id(s.next_id);
        s.next_id += 1;
        m.name = format!("{}.disp{}", m.name, m.id.0);
        *id = m.id;
        s.materials.push(m);
    }
    Ok(mats)
}

/// Displace the meshes of the `disp=` objects `on` picks.
fn displace(
    s: &mut Scene,
    load: &mut dyn Source,
    on: &dyn Fn(&Object) -> bool,
    stats: &mut Vec<Stat>,
) {
    let world = worlds(s);
    for i in 0..s.objects.len() {
        let o = &s.objects[i];
        let (Some(d), true, ObjKind::Mesh(mi)) = (o.disp.clone(), on(o), &o.kind) else {
            continue;
        };
        let (from, id, t0) = (mi.mesh, o.id, Instant::now());
        let mut st = Stat {
            obj: o.name.clone(),
            disp: true,
            ..Default::default()
        };
        let skinned = mi.skin.is_some() || !mi.morph.is_empty();
        s.objects[i].disp = None;
        let mut run = |s: &mut Scene| -> Result<(kiln_ir::Mesh, Arc<MeshData>), String> {
            if skinned {
                return Err("disp= does not work on skinned or morphing meshes yet".into());
            }
            let m = s.meshes.iter().find(|m| m.id == from);
            let mut m = m.ok_or("no mesh")?.clone();
            let data = match &m.src {
                MeshSrc::Inline(d) => (**d).clone(),
                _ => load.mesh(&m).ok_or("its mesh could not be read")?,
            };
            let (h, stamp) = if d.src == "bump" {
                let h = load.bump(s, id, &data)?;
                m.mats = no_bump(s, i, load)?;
                s.objects[i].mats.clear();
                h
            } else {
                load.height(s, &d.src)?
            };
            let eyes = load.eyes(s, id);
            let dice = Dice {
                px: d.dice,
                max: MAX_TRIS,
                relief: None,
            };
            let w = world.get(&id).copied().unwrap_or(IDENT);
            let up = |p: &crate::displace::Point| (h(p) - d.mid) * d.height;
            let mut key = crate::subsurf::hash(&data, stamp);
            let near = eyes
                .iter()
                .flat_map(|e| [e.pos[0], e.pos[1], e.pos[2], e.px]);
            let own = [d.height, d.mid, d.dice];
            for x in w.iter().flatten().copied().chain(near).chain(own) {
                crate::subsurf::bits(&mut key, u64::from(x.to_bits()));
            }
            let make = || (crate::displace::mesh(&data, &w, &eyes, dice, &up), 0);
            Ok((m, crate::subsurf::kept(key, make).0))
        };
        match run(s) {
            Err(e) => st.err = Some(e),
            Ok((mut m, data)) => {
                for p in &data.prims {
                    st.verts += p.positions.len();
                    st.faces += p.indices.len() / 3;
                }
                m.id = Id(s.next_id);
                s.next_id += 1;
                m.name = format!("{}.disp{}", m.name, m.id.0);
                m.src = MeshSrc::Inline(Box::new((*data).clone()));
                if let ObjKind::Mesh(mi) = &mut s.objects[i].kind {
                    mi.mesh = m.id;
                }
                s.meshes.push(m);
            }
        }
        st.ms = t0.elapsed().as_secs_f64() * 1000.0;
        stats.push(st);
    }
}

/// Replace the mesh of every `subsurf=` object `on` picks by its subdivided one (objects with the
/// same mesh and settings share it).
fn subdivide(
    s: &mut Scene,
    load: &mut dyn Source,
    on: &dyn Fn(&Object) -> bool,
    stats: &mut Vec<Stat>,
) {
    let mut made: Vec<(Id, kiln_ir::Subsurf, Id, Stat)> = vec![];
    for i in 0..s.objects.len() {
        let o = &s.objects[i];
        let (Some(u), true, ObjKind::Mesh(mi)) = (o.subsurf, on(o), &o.kind) else {
            continue;
        };
        let (from, name, t0) = (mi.mesh, o.name.clone(), Instant::now());
        s.objects[i].subsurf = None;
        let done = made.iter().find(|m| m.0 == from && m.1 == u).cloned();
        let (id, mut st) = match done {
            Some(m) => (m.2, m.3),
            None => {
                let mut st = Stat::default();
                let src = s.meshes.iter().find(|m| m.id == from).cloned();
                let data = match &src {
                    Some(kiln_ir::Mesh {
                        src: MeshSrc::Inline(d),
                        ..
                    }) => Some(crate::subsurf::cached(d, (&u).into())),
                    Some(m) => load
                        .mesh(m)
                        .map(|d| crate::subsurf::cached(&d, (&u).into())),
                    None => None,
                };
                let (Some(mut m), Some((d, levels))) = (src, data) else {
                    st.obj = name;
                    st.err = Some("subsurf: its mesh could not be read".into());
                    stats.push(st);
                    continue;
                };
                st.levels = levels;
                for p in d.prims.iter().filter(|p| p.mode == 4) {
                    st.verts += p.positions.len();
                    st.faces += p.indices.len() / 6;
                }
                let mut n = format!("{}.sub{}", m.name, u.levels);
                while s.meshes.iter().any(|x| x.name == n) {
                    n.push('_');
                }
                m.id = Id(s.next_id);
                s.next_id += 1;
                m.name = n;
                m.src = MeshSrc::Inline(Box::new((*d).clone()));
                let id = m.id;
                s.meshes.push(m);
                made.push((from, u, id, st.clone()));
                (id, st)
            }
        };
        if let ObjKind::Mesh(mi) = &mut s.objects[i].kind {
            mi.mesh = id;
        }
        st.obj = name;
        st.ms = t0.elapsed().as_secs_f64() * 1000.0;
        stats.push(st);
    }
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

/// Values kept under `name` (`store name=color`), by corner.
fn named(m: &Mesh, name: &str) -> Option<Vec<V3>> {
    if !m.attrs.contains_key(name) && !m.face_attrs.contains_key(name) {
        return None;
    }
    let f = crate::field::Field::Attr(name.into());
    Some(crate::field::as_v(crate::more::Dom::corners(m).eval(&f)))
}

/// Polygon mesh to one triangle primitive (vertices per corner, so flat faces keep their normals).
pub fn to_data(m: &Mesh) -> MeshData {
    let cn = m
        .corner_normals
        .clone()
        .unwrap_or_else(|| m.corner_normals_flat());
    let p = PrimData {
        positions: m.corner_verts.iter().map(|v| m.pos[*v as usize]).collect(),
        normals: cn,
        indices: m.corner_tris().into_iter().flatten().collect(),
        colors: named(m, "color").map_or(vec![], |c| {
            c.into_iter().map(|c| [c[0], c[1], c[2], 1.0]).collect()
        }),
        uv0: named(m, "uv").map_or(vec![], |c| {
            c.into_iter().map(|c| [c[0], 1.0 - c[1]]).collect()
        }),
        ..Default::default()
    };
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
pub fn worlds(s: &Scene) -> Map<Id, M4> {
    let by: Map<Id, &Object> = s.objects.iter().map(|o| (o.id, o)).collect();
    let mut out: Map<Id, kiln_ir::math::Mat4> = Map::default();
    fn go(
        id: Id,
        by: &Map<Id, &Object>,
        out: &mut Map<Id, kiln_ir::math::Mat4>,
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
pub fn lower(s: &Scene, load: &mut dyn Source) -> (Scene, Vec<Stat>) {
    if !has_geo(s) {
        return (s.clone(), vec![]);
    }
    // plain objects first, so a graph that instances one gets its smooth mesh
    let mut stats = vec![];
    let mut first = s.clone();
    let lands = lands(&mut first, load, &mut stats);
    subdivide(&mut first, load, &|o| o.geo.is_none(), &mut stats);
    uvs(&mut first, load, &|o| o.geo.is_none(), &mut stats);
    // and one that covers it stands on its relief
    displace(&mut first, load, &|o| o.geo.is_none(), &mut stats);
    if !first.objects.iter().any(|o| o.geo.is_some()) {
        return (first, stats);
    }
    let s = &first;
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
            for name in crate::place::names(n).iter().filter(|_| n.kind == "place") {
                let t = s.objects.iter().find(|x| &x.name == name);
                wanted.extend(t.and_then(mesh_of));
            }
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
            if let Some(d) = load.mesh(me) {
                cache.insert(me.id, Arc::new(from_data(&d)));
            }
        }
    }
    // where the copies of a `place` line stand, or what a line has built (a path along a curve), for later lines that
    // ask (`avoid=`, `near=`, `on=`)
    let mut feet: HashMap<String, (Arc<Mesh>, M4)> = HashMap::new();
    let asked = |o: &Object| -> Vec<String> {
        let g = o.geo.iter().flat_map(|g| &g.nodes);
        g.filter(|n| n.kind == "place")
            .flat_map(crate::place::names)
            .filter(|n| *n != o.name)
            .collect()
    };
    let asked_all: HashSet<String> = s.objects.iter().flat_map(asked).collect();
    let mut out = s.clone();
    let mut fur = Copies::of(s);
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
    let mut hosts: Vec<&Object> = s.objects.iter().filter(|o| o.geo.is_some()).collect();
    let places = |o: &Object| o.geo.is_some() && mesh_of(o).is_none();
    let after = |o: &Object| {
        let names = asked(o);
        s.objects
            .iter()
            .any(|x| places(x) && names.contains(&x.name))
    };
    hosts.sort_by_cached_key(|o| after(o));
    for host in hosts {
        let g = host.geo.as_ref().expect("geo");
        let lookup = |name: &str| -> Option<(Arc<Mesh>, M4)> {
            if let Some(m) = feet.get(name) {
                return Some(m.clone());
            }
            let o = s.objects.iter().find(|o| o.name == name)?;
            let m = cache.get(&mesh_of(o)?)?.clone();
            Some((m, world.get(&o.id).copied().unwrap_or(IDENT)))
        };
        let t0 = Instant::now();
        if let Some(n) = crate::curves::of(g) {
            let name = uniq(&mut mesh_names, format!("{}.geo", host.name));
            let mut st = crate::curves::lower(s, &mut out, host, n, &world, load, name);
            st.ms = t0.elapsed().as_secs_f64() * 1000.0;
            stats.push(st);
            if asked_all.contains(&host.name) {
                let made = out.objects.iter().find(|o| o.id == host.id).and_then(mesh_of);
                let made = made.and_then(|id| out.meshes.iter().find(|m| m.id == id));
                if let Some(MeshSrc::Inline(d)) = made.map(|m| &m.src) {
                    let w = world.get(&host.id).copied().unwrap_or(IDENT);
                    feet.insert(host.name.clone(), (Arc::new(from_data(d)), w));
                }
            }
            continue;
        }
        // what `place` asks files and the camera for
        let (mut pictures, mut eyes) = (HashMap::new(), vec![]);
        for n in g.nodes.iter().filter(|n| n.kind == "place") {
            if let Some(kiln_ir::GeoArg::Text(f)) = n.arg("mask") {
                // a mask of the land it covers, or a file
                let on = match n.arg("on") {
                    Some(kiln_ir::GeoArg::Text(t)) => t,
                    _ => &host.name,
                };
                let own = lands.get(on).and_then(|l| l.mask(f));
                pictures.insert(
                    f.clone(),
                    own.map_or_else(|| load.picture(f), |g| Ok(Arc::new(g))),
                );
            }
            if n.arg("fade").is_some() {
                eyes = load.eyes(s, host.id);
            }
        }
        let host_mesh = mesh_of(host).and_then(|m| cache.get(&m).cloned());
        let env = Env {
            host: host_mesh,
            host_world: world.get(&host.id).copied().unwrap_or(IDENT),
            object: &lookup,
            picture: &|f| {
                pictures
                    .get(f)
                    .cloned()
                    .unwrap_or(Err(format!("{f}: not read")))
            },
            eyes: &eyes,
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
        if asked_all.contains(&host.name) && mesh_of(host).is_none() {
            let w = world.get(&host.id).copied().unwrap_or(IDENT);
            let source = |n: &str| {
                let o = s.objects.iter().find(|o| o.name == n)?;
                cache.get(&mesh_of(o)?)
            };
            let made = match face_mesh {
                Some(m) => (Arc::new(m.clone()), w),
                None => (Arc::new(stand(&flat, &w, &source)), IDENT),
            };
            feet.insert(host.name.clone(), made);
        }
        let mut inline: HashMap<usize, Id> = HashMap::new();
        let tints = match geo.inst.as_ref().and_then(|i| i.attrs.get("tint")) {
            Some(Col::V(t)) if t.len() == flat.len() => &t[..],
            _ => &[],
        };
        let mut tinted: HashMap<(Id, usize), Id> = HashMap::new();
        let mut split: HashMap<Id, Vec<(Id, usize)>> = HashMap::new();
        let placed = g.nodes.iter().any(|n| n.kind == "place");
        for (k, (m, t)) in flat.iter().enumerate() {
            let mut turn = None;
            let mut from = None;
            let (mesh, mut mats) = match t {
                Target::Object(name) => {
                    let Some(src) = s.objects.iter().find(|o| &o.name == name) else {
                        continue;
                    };
                    let Some(mid) = mesh_of(src) else {
                        continue;
                    };
                    from = Some(src).filter(|o| !o.strands.is_empty() || !o.paint.is_empty());
                    // a copy of a leaf that lies on its face lies on its face
                    turn = Some(src.xf.rot).filter(|r| placed && *r != [0.0; 3]);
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
            if let Some([step, amount, _]) = tints.get(k) {
                // every slot's material in this copy's colour
                let own = s
                    .meshes
                    .iter()
                    .find(|x| x.id == mesh)
                    .map_or(&[][..], |x| &x.mats);
                mats.extend(own.iter().skip(mats.len()).copied().collect::<Vec<_>>());
                for m in &mut mats {
                    let step = *step as usize;
                    *m = *tinted.entry((*m, step)).or_insert_with(|| {
                        let Some(src) = s.materials.iter().find(|x| x.id == *m) else {
                            return *m;
                        };
                        let mut c = src.clone();
                        c.id = Id(out.next_id);
                        out.next_id += 1;
                        c.name = format!("{}.{}.t{step}", src.name, host.name);
                        tint(&mut c.base, step, *amount);
                        let id = c.id;
                        out.materials.push(c);
                        id
                    });
                }
            }
            // tinted copies of a mesh in several materials go one object per material, so the copies in all
            // colours still share the shapes (not with strands: they grow over the whole mesh)
            let parts: Vec<(Id, Vec<Id>)> =
                if from.is_none() && tints.get(k).is_some() && mats.len() > 1 {
                    let p = split.entry(mesh).or_insert_with(|| {
                        let src = s.meshes.iter().find(|x| x.id == mesh);
                        let data = src.and_then(|x| load.mesh(x));
                        let (Some(src), Some(data)) = (src, data) else {
                            return vec![];
                        };
                        let mut v = vec![];
                        for (i, p) in data.prims.into_iter().enumerate() {
                            let id = Id(out.next_id);
                            out.next_id += 1;
                            let own = src.mats.get(i).or(src.mats.last()).copied();
                            out.meshes.push(kiln_ir::Mesh {
                                id,
                                name: uniq(&mut mesh_names, format!("{}.{i}", src.name)),
                                src: MeshSrc::Inline(Box::new(MeshData { prims: vec![p] })),
                                mats: own.into_iter().collect(),
                                targets: vec![],
                                extras: Default::default(),
                            });
                            v.push((id, i));
                        }
                        v
                    });
                    p.iter()
                        .map(|(id, i)| (*id, vec![mats[(*i).min(mats.len() - 1)]]))
                        .collect()
                } else {
                    vec![(mesh, mats)]
                };
            let (t, mut q, sc) = mat4_decompose(&from_m4(m));
            if let Some(r) = turn {
                q = kiln_ir::math::quat_mul(q, euler_to_quat(r.map(f64::from)));
            }
            let e = quat_to_euler(q);
            for (mesh, mats) in parts {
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
                o.shadow_catcher = host.shadow_catcher;
                o.holdout = host.holdout;
                o.mats = mats;
                o.tags = vec!["geo".into()];
                o.kind = ObjKind::Mesh(MeshInst {
                    mesh,
                    skin: None,
                    morph: vec![],
                    outline: None,
                });
                if let Some(src) = from {
                    o.paint = src.paint.clone();
                    let size = |m: Option<&M4>| {
                        m.map_or(1.0, |m| {
                            strands::stretch(&from_m4(m)).iter().product::<f32>().cbrt()
                        })
                    };
                    let own = size(world.get(&src.id)).max(1e-6);
                    let k = size(world.get(&host.id))
                        * sc.iter().product::<f64>().abs().cbrt() as f32
                        / own;
                    o.strands = fur.take(&src.strands, k);
                    if let Some(e) = fur.full(&src.name) {
                        st.err = Some(e);
                    }
                }
                out.objects.push(o);
            }
            st.instances += 1;
        }
        stats.push(st);
    }
    subdivide(&mut out, load, &|_| true, &mut stats);
    uvs(&mut out, load, &|_| true, &mut stats);
    displace(&mut out, load, &|_| true, &mut stats);
    (out, stats)
}

#[derive(Clone, Debug)]
enum Target {
    Object(String),
    Geo(Arc<Geometry>),
}

/// The ground each copy stands on, in the world: the outline of its lowest twentieth, from above.
fn stand<'a>(flat: &[(M4, Target)], w: &M4, mesh: &dyn Fn(&str) -> Option<&'a Arc<Mesh>>) -> Mesh {
    let mut shapes: HashMap<&str, Vec<V3>> = HashMap::new();
    let mut o = Mesh::default();
    for (m, t) in flat {
        let Target::Object(n) = t else { continue };
        let rim = shapes.entry(n).or_insert_with(|| {
            let Some(m) = mesh(n) else { return vec![] };
            let top = m.pos.iter().map(|p| p[2]).fold(0.0, f32::max);
            let low = m.pos.iter().filter(|p| p[2] <= top * 0.05);
            let mut v: Vec<V3> = low.map(|p| [p[0], p[1], 0.0]).collect();
            v.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
            v.dedup();
            // half the outline one way, half back
            let half = |it: &mut dyn Iterator<Item = &V3>| {
                let mut h: Vec<V3> = vec![];
                for p in it {
                    while let [.., a, b] = h[..] {
                        if (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]) > 0.0 {
                            break;
                        }
                        h.pop();
                    }
                    h.push(*p);
                }
                h.pop();
                h
            };
            let mut rim = half(&mut v.iter());
            rim.extend(half(&mut v.iter().rev()));
            rim
        });
        if rim.len() < 3 {
            continue;
        }
        let (to, first) = (mmul(w, m), o.pos.len() as u32);
        o.pos.extend(rim.iter().map(|p| xform(&to, *p)));
        o.push_face(&(first..o.pos.len() as u32).collect::<Vec<_>>());
    }
    o
}

/// A base colour in one of the steps of `place tint=`: lighter or darker, warmer or cooler.
fn tint(base: &mut [f32; 4], step: usize, amount: f32) {
    const T: [[f32; 2]; crate::place::TINTS] = [
        [-0.55, -0.3],
        [-0.3, 0.6],
        [-0.1, -0.7],
        [0.1, 0.35],
        [0.35, -0.15],
        [0.6, 0.8],
    ];
    let [light, warm] = T[step % T.len()].map(|x| x * amount);
    let k = [1.0 + 0.45 * warm, 1.0 + 0.12 * warm, 1.0 - 0.55 * warm];
    for (b, k) in base.iter_mut().zip(k) {
        *b = (*b * k * (1.0 + 0.8 * light)).clamp(0.0, 1.0);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn tufts(count: u32) -> (Scene, Vec<Stat>) {
        let src = format!(
            "kiln 1\nscene s\nmesh g plane size=4\nmesh t cube size=0.1\nobj Ground mesh=g\nobj Tuft mesh=t scale=2 hide=true\n\
             strands Tuft count={count} length=0.05 near=0,0,0.1,1\nobj Tufts shadow_catcher=true\ngeo Tufts scatter on=Ground inst=Tuft density=0.5 seed=3 scale=0.5\n"
        );
        let s = kiln_lang::parse(&src).unwrap_or_else(|e| panic!("{e:?}"));
        lower(&s, &mut |m: &kiln_ir::Mesh| match &m.src {
            MeshSrc::Prim(p) => Some(kiln_io_prim(p)),
            _ => None,
        })
    }

    /// Any small mesh does: strands are not grown here.
    fn kiln_io_prim(_: &kiln_ir::Prim) -> MeshData {
        let positions = vec![[-2., -2., 0.], [2., -2., 0.], [2., 2., 0.], [-2., 2., 0.]];
        MeshData {
            prims: vec![PrimData {
                positions,
                indices: vec![0, 1, 2, 0, 2, 3],
                ..PrimData::default()
            }],
        }
    }

    /// A path that a `curve` line built is ground to keep clear of, to gather at and to stand on.
    #[test]
    fn copies_know_a_path_along_a_curve() {
        let run = |keys: &str| {
            let t = format!(
                "mesh g plane size=4\nobj Ground mesh=g scale=5\nmesh c cube size=0.1\nobj Peg mesh=c hide=true\n\
                 obj Pegs\ngeo Pegs place inst=Peg density=4 seed=2 {keys}\n\
                 obj Path pos=1,0,0\ngeo Path curve path=\"0,-9,0.1 2,0,0.1 0,9,0.1\" shape=ribbon:3\n"
            );
            let s = kiln_lang::parse(&t).unwrap();
            let (out, stats) = lower(&s, &mut |m: &kiln_ir::Mesh| match &m.src {
                MeshSrc::Prim(p) => Some(kiln_io_prim(p)),
                _ => None,
            });
            assert!(stats.iter().all(|x| x.err.is_none()), "{stats:?}");
            // the path is shorter than the ground
            let at = |o: &&Object| o.name.starts_with("Pegs.") && o.xf.pos[1].abs() < 8.5;
            out.objects.iter().filter(at).map(|o| o.xf.pos).collect::<Vec<_>>()
        };
        // the path's middle, by eye of its three points
        let off = |p: &[f32; 3]| (p[0] - 1.0 - 2.0 * (1.0 - (p[1] / 9.0).powi(2))).abs();
        let all = run("on=Ground");
        assert!(all.iter().filter(|p| off(p) < 1.0).count() > 50);
        let clear = run("on=Ground avoid=Path:0.3");
        assert!(clear.len() > 800 && clear.iter().all(|p| off(p) > 1.0), "{}", clear.len());
        let on = run("on=Path");
        assert!(on.len() > 100 && on.iter().all(|p| off(p) < 2.2 && p[2] > 0.05), "{}", on.len());
    }

    /// The `rot=` of what is placed counts, under the random turn of each copy.
    #[test]
    fn copies_keep_the_turn_of_their_source() {
        let run = |rot: &str| {
            let t = format!(
                "mesh g plane size=4\nobj Ground mesh=g\nmesh c cube size=0.1\nobj Leaf mesh=c {rot} hide=true\n\
                 obj Leaves\ngeo Leaves place on=Ground inst=Leaf density=9 seed=2 tilt=10\n"
            );
            let s = kiln_lang::parse(&t).unwrap();
            let (out, _) = lower(&s, &mut |m: &kiln_ir::Mesh| match &m.src {
                MeshSrc::Prim(p) => Some(kiln_io_prim(p)),
                _ => None,
            });
            let copies = out.objects.iter().filter(|o| o.name.starts_with("Leaves."));
            // where the copy's own up points
            copies.map(|o| (o.xf.pos, o.xf.matrix()[2][2])).collect::<Vec<_>>()
        };
        let (up, over) = (run(""), run("rot=180,0,0"));
        assert!(up.len() > 100 && up.len() == over.len());
        for (a, b) in up.iter().zip(&over) {
            assert!(a.0 == b.0 && a.1 > 0.98 && (a.1 + b.1).abs() < 1e-4, "{a:?} {b:?}");
        }
    }

    #[test]
    fn scattered_copies_keep_their_strands() {
        let (s, st) = tufts(200);
        let copies: Vec<&Object> = s
            .objects
            .iter()
            .filter(|o| o.name.starts_with("Tufts."))
            .collect();
        assert!(copies.len() > 2 && st[0].err.is_none(), "{st:?}");
        for o in copies {
            // strands are metres in the scene: a copy of another size has them at its own
            let k = o.xf.scale[0] / 2.0;
            assert!(o.shadow_catcher && !o.holdout, "what rays see comes from the host");
            let x = &o.strands[0];
            assert!(
                x.count == 200
                    && (x.length - 0.05 * k).abs() < 1e-6
                    && (x.near.unwrap()[3] - k).abs() < 1e-5,
                "{k} {x:?}"
            );
        }
        // too many for the card: said, not drawn
        let (s, st) = tufts(2_000_000);
        let bald = s
            .objects
            .iter()
            .filter(|o| o.name.starts_with("Tufts.") && o.strands.is_empty())
            .count();
        let e = st[0].err.clone().unwrap();
        assert!(
            bald > 0 && e.starts_with(&format!("{bald} copies of 'Tuft' have no strands")),
            "{e}"
        );
    }
}

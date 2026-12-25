//! Scene geometry at a frame: per-mesh BVHs (cached across revisions, keyed by mesh source) placed
//! by animated world matrices, plus the scene's animation tracks.
use crate::bvh::{ray_tri, ray_tri_side, Aabb, Bvh, V3};
use kiln_io::glb::Assets;
use kiln_ir::math::{self, Mat4};
use kiln_ir::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, Weak};

/// Apply a row-major affine matrix to a point.
///
/// ```
/// let mut m = kiln_ir::math::IDENTITY;
/// m[2][3] = 2.0;
/// assert_eq!(kiln_oracle::geo::xform(&m, [1.0, 0.0, 0.0]), [1.0, 0.0, 2.0]);
/// ```
pub fn xform(m: &Mat4, p: V3) -> V3 {
    let (x, y, z) = (p[0] as f64, p[1] as f64, p[2] as f64);
    [
        (m[0][0] * x + m[0][1] * y + m[0][2] * z + m[0][3]) as f32,
        (m[1][0] * x + m[1][1] * y + m[1][2] * z + m[1][3]) as f32,
        (m[2][0] * x + m[2][1] * y + m[2][2] * z + m[2][3]) as f32,
    ]
}

/// Apply the linear part of a matrix to a direction.
///
/// ```
/// let m = kiln_ir::math::IDENTITY;
/// assert_eq!(kiln_oracle::geo::xdir(&m, [0.0, 0.0, -1.0]), [0.0, 0.0, -1.0]);
/// ```
pub fn xdir(m: &Mat4, d: V3) -> V3 {
    let (x, y, z) = (d[0] as f64, d[1] as f64, d[2] as f64);
    [
        (m[0][0] * x + m[0][1] * y + m[0][2] * z) as f32,
        (m[1][0] * x + m[1][1] * y + m[1][2] * z) as f32,
        (m[2][0] * x + m[2][1] * y + m[2][2] * z) as f32,
    ]
}

/// Inverse of an affine matrix (general 3x3 inverse + translation); identity when singular.
///
/// ```
/// let m = kiln_ir::math::trs_to_mat4([1.0, 2.0, 3.0], [0.0, 0.0, 0.0, 1.0], [2.0, 2.0, 2.0]);
/// let i = kiln_oracle::geo::inverse(&m);
/// let p = kiln_oracle::geo::xform(&i, kiln_oracle::geo::xform(&m, [0.5, 0.5, 0.5]));
/// assert!((p[0] - 0.5).abs() < 1e-6);
/// ```
pub fn inverse(m: &Mat4) -> Mat4 {
    let a = |r: usize, c: usize| m[r][c];
    let det = a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1))
        - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0));
    if det.abs() < 1e-300 {
        return math::IDENTITY;
    }
    let id = 1.0 / det;
    let mut r = math::IDENTITY;
    r[0][0] = (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1)) * id;
    r[0][1] = (a(0, 2) * a(2, 1) - a(0, 1) * a(2, 2)) * id;
    r[0][2] = (a(0, 1) * a(1, 2) - a(0, 2) * a(1, 1)) * id;
    r[1][0] = (a(1, 2) * a(2, 0) - a(1, 0) * a(2, 2)) * id;
    r[1][1] = (a(0, 0) * a(2, 2) - a(0, 2) * a(2, 0)) * id;
    r[1][2] = (a(0, 2) * a(1, 0) - a(0, 0) * a(1, 2)) * id;
    r[2][0] = (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0)) * id;
    r[2][1] = (a(0, 1) * a(2, 0) - a(0, 0) * a(2, 1)) * id;
    r[2][2] = (a(0, 0) * a(1, 1) - a(0, 1) * a(1, 0)) * id;
    for row in r.iter_mut().take(3) {
        row[3] = -(row[0] * m[0][3] + row[1] * m[1][3] + row[2] * m[2][3]);
    }
    r
}

/// Vertices in a box of [`MeshGeo::bounds`].
const BLOCK: usize = 32;

/// Triangles of one mesh (mesh-local space) with a BVH and the primitive (material slot) of each
/// triangle.
#[derive(Debug, Default)]
pub struct MeshGeo {
    pub tris: Vec<[V3; 3]>,
    /// Vertex indices (into `verts`) of each triangle.
    pub idx: Vec<[u32; 3]>,
    pub prim: Vec<u16>,
    pub verts: Vec<V3>,
    /// Vertices that no triangle has.
    pub loose: Vec<u32>,
    /// Made when the first ray or box asks for it ([`MeshGeo::bvh`]): most meshes of a big scene are never asked.
    bvh: OnceLock<Bvh>,
    /// Boxes of the vertices, [`BLOCK`] at a time, and of these boxes, [`BLOCK`] at a time ([`MeshGeo::bounds`]).
    blocks: OnceLock<[Vec<Aabb>; 2]>,
    pub bb: Aabb,
    /// Joints and weights per vertex of `verts` (skinned meshes only).
    pub skin: Option<SkinWeights>,
}

/// Joint indices and weights per vertex.
pub type SkinWeights = (Vec<[u16; 4]>, Vec<[f32; 4]>);

impl MeshGeo {
    /// Build from mesh arrays (triangle-mode primitives; other modes count as points only).
    ///
    /// ```
    /// let d = kiln_io::prim::build(&kiln_ir::Prim::Cube { size: 2.0 });
    /// let g = kiln_oracle::MeshGeo::from_data(&d);
    /// assert_eq!(g.tris.len(), 12);
    /// assert_eq!(g.bb.size(), [2.0; 3]);
    /// ```
    pub fn from_data(d: &MeshData) -> MeshGeo {
        let mut g = MeshGeo::default();
        let mut joints = vec![];
        let mut weights = vec![];
        let skinned = d.prims.iter().any(|p| !p.joints.is_empty());
        for (pi, p) in d.prims.iter().enumerate() {
            let base = g.verts.len();
            g.verts.extend_from_slice(&p.positions);
            if skinned {
                for i in 0..p.positions.len() {
                    joints.push(p.joints.get(i).copied().unwrap_or([0; 4]));
                    weights.push(p.weights.get(i).copied().unwrap_or([0.0; 4]));
                }
            }
            if p.mode != 4 {
                continue;
            }
            let idx: Vec<u32> = if p.indices.is_empty() {
                (0..p.positions.len() as u32).collect()
            } else {
                p.indices.clone()
            };
            let n = p.positions.len() as u32;
            for t in idx.as_chunks::<3>().0 {
                if t.iter().all(|&k| k < n) {
                    let k = [base as u32 + t[0], base as u32 + t[1], base as u32 + t[2]];
                    g.tris.push(k.map(|i| g.verts[i as usize]));
                    g.idx.push(k);
                    g.prim.push(pi.min(u16::MAX as usize) as u16);
                }
            }
        }
        let mut used = vec![false; g.verts.len()];
        g.idx.iter().flatten().for_each(|&i| used[i as usize] = true);
        g.loose = (0..used.len() as u32).filter(|&i| !used[i as usize]).collect();
        g.bb = Aabb::of(&g.verts);
        if skinned {
            g.skin = Some((joints, weights));
        }
        g
    }

    /// The search tree over the triangles.
    pub fn bvh(&self) -> &Bvh {
        self.bvh.get_or_init(|| Bvh::build(&self.tris.iter().map(|t| Aabb::of(t)).collect::<Vec<_>>()))
    }

    /// The exact box of all vertices placed by `m`: the same as of every [`xform`] of them. Only the vertices that can
    /// reach its sides are looked at.
    ///
    /// ```
    /// use kiln_oracle::{geo::xform, Aabb, MeshGeo};
    /// let g = MeshGeo::from_data(&kiln_io::prim::build(&kiln_ir::Prim::Sphere { r: 1.0, seg: 64, rings: 32 }));
    /// let m = kiln_ir::math::trs_to_mat4([1.0, 2.0, 3.0], [0.1, 0.7, 0.1, 0.7], [1.0, 2.0, 0.5]);
    /// let all: Vec<_> = g.verts.iter().map(|v| xform(&m, *v)).collect();
    /// assert_eq!(g.bounds(&m), Aabb::of(&all));
    /// ```
    pub fn bounds(&self, m: &Mat4) -> Aabb {
        let [blocks, groups] = self.blocks();
        // the furthest each block can reach along the three axes, rounded outwards
        let reach = |b: &Aabb| {
            let mut r = Aabb::EMPTY;
            for (i, row) in m.iter().take(3).enumerate() {
                let (mut mid, mut half, mut size) = (row[3], 0.0, row[3].abs());
                for (m, (lo, hi)) in row.iter().zip(b.min.iter().zip(&b.max)) {
                    let (lo, hi) = (f64::from(*lo), f64::from(*hi));
                    mid += m * (lo + hi) * 0.5;
                    half += m.abs() * (hi - lo) * 0.5;
                    size += m.abs() * lo.abs().max(hi.abs());
                }
                half += size * 1e-12;
                (r.min[i], r.max[i]) = ((mid - half) as f32, (mid + half) as f32);
            }
            r
        };
        let mut bb = Aabb::EMPTY;
        let take = |i: usize, bb: &mut Aabb| {
            self.verts[i * BLOCK..].iter().take(BLOCK).for_each(|v| bb.grow(xform(m, *v)));
        };
        if blocks.len() < 4 {
            (0..blocks.len()).for_each(|i| take(i, &mut bb));
            return bb;
        }
        // not a number: looked at
        let inside = |f: &Aabb, bb: &Aabb| (0..3).all(|k| f.min[k] >= bb.min[k] && f.max[k] <= bb.max[k]);
        let end = |far: &[Aabb], side: usize| {
            let k = side / 2;
            let by = |a: &usize, b: &usize| match side % 2 {
                0 => far[*a].min[k].total_cmp(&far[*b].min[k]),
                _ => far[*b].max[k].total_cmp(&far[*a].max[k]),
            };
            (0..far.len()).min_by(by).unwrap_or(0)
        };
        let far: Vec<Aabb> = groups.iter().map(reach).collect();
        let mut part: Vec<Aabb> = Vec::with_capacity(BLOCK);
        // first those that reach furthest: few others are left then
        for side in 0..6 {
            let g = end(&far, side) * BLOCK;
            part.clear();
            part.extend(blocks[g..].iter().take(BLOCK).map(reach));
            take(g + end(&part, side), &mut bb);
        }
        for (g, _) in far.iter().enumerate().filter(|(_, f)| !inside(f, &bb)).collect::<Vec<_>>() {
            for (i, b) in blocks.iter().enumerate().skip(g * BLOCK).take(BLOCK) {
                if !inside(&reach(b), &bb) {
                    take(i, &mut bb);
                }
            }
        }
        bb
    }

    fn blocks(&self) -> &[Vec<Aabb>; 2] {
        self.blocks.get_or_init(|| {
            let small: Vec<Aabb> = self.verts.chunks(BLOCK).map(Aabb::of).collect();
            let around = |all: &[Aabb]| {
                all.iter().fold(Aabb::EMPTY, |a, b| Aabb {
                    min: std::array::from_fn(|k| a.min[k].min(b.min[k])),
                    max: std::array::from_fn(|k| a.max[k].max(b.max[k])),
                })
            };
            let big = small.chunks(BLOCK).map(around).collect();
            [small, big]
        })
    }

    /// Closest triangle hit in mesh space.
    ///
    /// ```
    /// let g = kiln_oracle::MeshGeo::from_data(&kiln_io::prim::build(&kiln_ir::Prim::Cube { size: 2.0 }));
    /// let (_, t) = g.ray([0.0, 0.0, 5.0], [0.0, 0.0, -1.0], 100.0).unwrap();
    /// assert!((t - 4.0).abs() < 1e-5);
    /// ```
    pub fn ray(&self, o: V3, d: V3, tmax: f32) -> Option<(usize, f32)> {
        let tris = &self.tris;
        self.bvh()
            .ray(o, d, tmax, &mut |i, tm| ray_tri(o, d, &tris[i], tm))
    }
}

/// Exact world bounds of every instance. One that stands where it stood keeps its box: a wood has thousands of big trees,
/// and an edit moves one of them.
fn world_boxes(insts: &mut [Inst], last: &mut HashMap<Id, (Weak<MeshGeo>, Mat4, Aabb)>) {
    let mut todo: Vec<&mut Inst> = vec![];
    for i in insts.iter_mut() {
        match last.get(&i.id) {
            Some((mesh, m, bb)) if *m == i.m && std::ptr::eq(mesh.as_ptr(), Arc::as_ptr(&i.mesh)) => i.bb = *bb,
            _ => todo.push(i),
        }
    }
    let measure = |i: &mut Inst| i.bb = i.mesh.bounds(&i.m);
    let verts: usize = todo.iter().map(|i| i.mesh.verts.len()).sum();
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    if verts < 4_000_000 || cores < 2 {
        todo.into_iter().for_each(measure);
    } else {
        let next = std::sync::Mutex::new(todo.into_iter());
        std::thread::scope(|s| {
            for _ in 0..cores {
                s.spawn(|| loop {
                    let some: Vec<&mut Inst> = next.lock().unwrap_or_else(|e| e.into_inner()).by_ref().take(16).collect();
                    if some.is_empty() {
                        break;
                    }
                    some.into_iter().for_each(measure);
                });
            }
        });
    }
    last.clear();
    last.extend(insts.iter().map(|i| (i.id, (Arc::downgrade(&i.mesh), i.m, i.bb))));
}

/// Mesh data cache keyed by mesh source (asset ref / primitive), shared across revisions.
pub struct MeshCache {
    pub assets: Assets,
    map: HashMap<String, Arc<MeshGeo>>,
    /// The box of every object in the last [`Geo::build`], with the mesh and the place it is of.
    boxes: HashMap<Id, (Weak<MeshGeo>, Mat4, Aabb)>,
    counts: HashMap<String, Option<usize>>,
}

impl MeshCache {
    /// Cache resolving asset paths against `dir` (the `.kiln` file's directory).
    ///
    /// ```
    /// let c = kiln_oracle::MeshCache::new(".");
    /// assert_eq!(c.len(), 0);
    /// ```
    pub fn new(dir: impl Into<PathBuf>) -> MeshCache {
        MeshCache {
            assets: Assets::new(dir),
            map: HashMap::new(),
            boxes: HashMap::new(),
            counts: HashMap::new(),
        }
    }

    /// Number of cached meshes.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Is the cache empty?
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Load the meshes of files at the same time, so that [`MeshCache::get`] has them. What cannot be read is left to
    /// `get`, which says why.
    fn ready<'a>(&mut self, all: impl Iterator<Item = &'a Mesh>) {
        let mut todo: Vec<(String, &AssetRef)> = vec![];
        for m in all {
            let MeshSrc::Ref(r) = &m.src else { continue };
            let key = r.to_string();
            if !self.map.contains_key(&key) && !todo.iter().any(|t| t.0 == key) {
                todo.push((key, r));
            }
        }
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(todo.len());
        if cores < 2 {
            return;
        }
        self.assets.open(&todo.iter().map(|t| t.1.file.as_str()).collect::<Vec<_>>());
        let jobs: Vec<_> = todo.into_iter().filter_map(|(k, r)| Some((k, self.assets.held(&r.file)?, r))).collect();
        let next = std::sync::Mutex::new(jobs.into_iter());
        let one = || {
            let mut got = vec![];
            loop {
                let Some((k, a, r)) = next.lock().unwrap_or_else(|e| e.into_inner()).next() else { break got };
                if let Ok(d) = kiln_io::load::mesh_shape(a, r) {
                    let g = MeshGeo::from_data(&d);
                    g.blocks();
                    got.push((k, Arc::new(g)));
                }
            }
        };
        let got: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = (0..cores).map(|_| s.spawn(one)).collect();
            all.into_iter().flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
        });
        self.map.extend(got);
    }

    /// Triangles of a mesh from a file, as the file states them: asked before [`MeshCache::get`] builds a big one in vain.
    ///
    /// ```
    /// let m = kiln_ir::Mesh { id: kiln_ir::Id(1), name: "b".into(), src: kiln_ir::MeshSrc::Prim(kiln_ir::Prim::Cube { size: 1.0 }), mats: vec![], targets: vec![], extras: Default::default() };
    /// assert_eq!(kiln_oracle::MeshCache::new(".").count(&m), None);
    /// ```
    pub fn count(&mut self, m: &Mesh) -> Option<usize> {
        let MeshSrc::Ref(r) = &m.src else { return None };
        let assets = &mut self.assets;
        let read = || kiln_io::load::mesh_tris(assets, r).ok().flatten();
        *self.counts.entry(r.to_string()).or_insert_with(read)
    }

    /// Closes the files of a scene whose meshes are all here: only those that move something or bind a skin are asked for
    /// again. A wood of six trees has half a gigabyte of them.
    ///
    /// ```
    /// let mut c = kiln_oracle::MeshCache::new(".");
    /// c.settle(&kiln_ir::Scene::new("s"));
    /// assert!(c.is_empty());
    /// ```
    pub fn settle(&mut self, s: &Scene) {
        let clips = s.clips.iter().filter_map(|c| c.src.as_ref());
        let skins = s.skins.iter().filter_map(|k| match &k.ibm {
            Ibm::Ref(r) => Some(r),
            _ => None,
        });
        self.assets
            .keep(clips.chain(skins).map(|r| r.file.as_str()));
    }

    /// Geometry of a mesh entity (loaded once per source).
    ///
    /// ```
    /// let mut c = kiln_oracle::MeshCache::new(".");
    /// let m = kiln_ir::Mesh { id: kiln_ir::Id(1), name: "b".into(), src: kiln_ir::MeshSrc::Prim(kiln_ir::Prim::Cube { size: 1.0 }), mats: vec![], targets: vec![], extras: Default::default() };
    /// assert_eq!(c.get(&m).unwrap().tris.len(), 12);
    /// ```
    pub fn get(&mut self, m: &Mesh) -> Result<Arc<MeshGeo>, String> {
        let key = match &m.src {
            MeshSrc::Ref(r) => r.to_string(),
            MeshSrc::Prim(p) => format!("{p:?}"),
            // lowered meshes (geo graphs, posed rigs) reuse ids with new data: key by content too
            MeshSrc::Inline(d) => format!("inline#{}#{:016x}", m.id.0, fingerprint(d)),
        };
        if let Some(g) = self.map.get(&key) {
            return Ok(g.clone());
        }
        let data = match &m.src {
            MeshSrc::Ref(r) => kiln_io::load::mesh_data(&mut self.assets, r)
                .map_err(|e| format!("mesh {}: {e}", m.name))?,
            MeshSrc::Prim(p) => kiln_io::prim::build(p),
            MeshSrc::Inline(d) => (**d).clone(),
        };
        let g = Arc::new(MeshGeo::from_data(&data));
        if matches!(m.src, MeshSrc::Inline(_)) {
            let id = format!("inline#{}#", m.id.0);
            self.map.retain(|k, _| !k.starts_with(&id));
        }
        self.map.insert(key, g.clone());
        Ok(g)
    }
}

/// FNV-1a over an inline mesh's positions and indices.
fn fingerprint(d: &kiln_ir::MeshData) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |x: u32| {
        for b in x.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for p in &d.prims {
        eat(p.positions.len() as u32);
        p.positions.iter().flatten().for_each(|v| eat(v.to_bits()));
        p.indices.iter().for_each(|i| eat(*i));
    }
    h
}

/// All animation tracks of a scene (glb clips loaded + inline tracks), grouped by target.
#[derive(Clone, Debug, Default)]
pub struct Anim {
    pub tracks: HashMap<Id, Vec<Track>>,
    /// Problems while loading clips.
    pub warnings: Vec<String>,
}

impl Anim {
    /// Load every clip's tracks.
    ///
    /// ```
    /// let s = kiln_ir::Scene::new("s");
    /// let a = kiln_oracle::Anim::load(&s, &mut kiln_io::glb::Assets::new("."));
    /// assert!(a.tracks.is_empty());
    /// ```
    pub fn load(s: &Scene, assets: &mut Assets) -> Anim {
        let mut a = Anim::default();
        for c in &s.clips {
            match kiln_io::load::clip_tracks(s, c, assets) {
                Ok((ts, skipped)) => {
                    if skipped > 0 {
                        a.warnings
                            .push(format!("clip {}: {skipped} channels skipped", c.name));
                    }
                    for t in ts {
                        a.tracks.entry(t.target).or_default().push(t);
                    }
                }
                Err(e) => a.warnings.push(format!("clip {}: {e}", c.name)),
            }
        }
        if s.has_moves() || s.has_shots() {
            match kiln_io::moves::of_scene(s, assets) {
                Ok(ts) => {
                    for t in &ts {
                        let v = a.tracks.entry(t.target).or_default();
                        v.retain(|o| o.prop != t.prop && !(t.prop == Prop::Quat && o.prop == Prop::Rot));
                    }
                    ts.into_iter().for_each(|t| a.tracks.entry(t.target).or_default().push(t));
                }
                Err(e) => a.warnings.push(format!("camera moves: {e}")),
            }
        }
        a
    }

    /// Value of an animated scalar property at `frame`, if animated.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut a = kiln_oracle::Anim::default();
    /// a.tracks.insert(Id(1), vec![Track { target: Id(1), prop: Prop::Lens, interp: Interp::Linear, times: vec![0.0, 10.0], values: vec![50.0, 60.0] }]);
    /// assert_eq!(a.value(Id(1), Prop::Lens, 5.0), Some(55.0));
    /// ```
    pub fn value(&self, id: Id, prop: Prop, frame: f32) -> Option<f32> {
        self.tracks
            .get(&id)?
            .iter()
            .find(|t| t.prop == prop)
            .map(|t| kiln_io::extras::sample(t, frame)[0])
    }

    /// Key frame range and animated properties of one object.
    ///
    /// ```
    /// let a = kiln_oracle::Anim::default();
    /// assert!(a.keys(kiln_ir::Id(1)).is_none());
    /// ```
    pub fn keys(&self, id: Id) -> Option<(f32, f32, usize, Vec<Prop>)> {
        let ts = self.tracks.get(&id)?;
        let (mut lo, mut hi, mut n) = (f32::INFINITY, f32::NEG_INFINITY, 0usize);
        let mut props: Vec<Prop> = vec![];
        for t in ts {
            if let (Some(a), Some(b)) = (t.times.first(), t.times.last()) {
                lo = lo.min(*a);
                hi = hi.max(*b);
            }
            n = n.max(t.times.len());
            if !props.contains(&t.prop) {
                props.push(t.prop);
            }
        }
        (lo <= hi).then_some((lo, hi, n, props))
    }

    /// World matrices of all objects at `frame` (object animation applied, Blender XYZ Euler,
    /// `T * R * S`).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let id = s.add_object(Object::new(Id(0), "A"));
    /// let mut a = kiln_oracle::Anim::default();
    /// a.tracks.insert(id, vec![Track { target: id, prop: Prop::Pos, interp: Interp::Linear, times: vec![0.0, 10.0], values: vec![0.0, 0.0, 0.0, 10.0, 0.0, 0.0] }]);
    /// assert_eq!(a.pose(&s, 5.0)[&id][0][3], 5.0);
    /// // smooth keys go as the renderer draws them: slowly at first
    /// let mut keys = vec![0.0; 18];
    /// keys[12] = 10.0;
    /// a.tracks.insert(id, vec![Track { target: id, prop: Prop::Pos, interp: Interp::Cubic, times: vec![0.0, 10.0], values: keys }]);
    /// assert!((a.pose(&s, 2.0)[&id][0][3] - 1.04).abs() < 1e-5);
    /// ```
    pub fn pose(&self, s: &Scene, frame: f32) -> HashMap<Id, Mat4> {
        let mut local: HashMap<Id, Mat4> = HashMap::with_capacity(s.objects.len());
        for o in &s.objects {
            let m = match self.tracks.get(&o.id) {
                None => o.xf.matrix(),
                Some(ts) => {
                    let f = |v: [f32; 3]| [v[0] as f64, v[1] as f64, v[2] as f64];
                    let mut t = f(o.xf.pos);
                    let mut q = math::euler_to_quat(f(o.xf.rot));
                    let mut sc = f(o.xf.scale);
                    for tr in ts {
                        if let Some(turn) = kiln_io::extras::turn_at(tr, frame) {
                            q = turn;
                            continue;
                        }
                        let v = kiln_io::extras::sample_at(tr, frame, s.timeline.fps);
                        match tr.prop {
                            Prop::Pos if v.len() >= 3 => {
                                t = [v[0] as f64, v[1] as f64, v[2] as f64]
                            }
                            Prop::Rot if v.len() >= 3 => {
                                q = math::euler_to_quat([v[0] as f64, v[1] as f64, v[2] as f64])
                            }
                            Prop::Quat if v.len() >= 4 => {
                                q = math::quat_normalize([
                                    v[0] as f64,
                                    v[1] as f64,
                                    v[2] as f64,
                                    v[3] as f64,
                                ])
                            }
                            Prop::Scale if v.len() >= 3 => {
                                sc = [v[0] as f64, v[1] as f64, v[2] as f64]
                            }
                            _ => {}
                        }
                    }
                    math::trs_to_mat4(t, q, sc)
                }
            };
            local.insert(o.id, m);
        }
        let mut world: HashMap<Id, Mat4> = HashMap::with_capacity(s.objects.len());
        // objects are in hierarchy (DFS) order after canonicalisation, but do not rely on it
        let parents: HashMap<Id, Id> = s.objects.iter().filter_map(|o| Some((o.id, o.parent?))).collect();
        fn go(
            parents: &HashMap<Id, Id>,
            id: Id,
            local: &HashMap<Id, Mat4>,
            world: &mut HashMap<Id, Mat4>,
            depth: usize,
        ) -> Mat4 {
            if let Some(m) = world.get(&id) {
                return *m;
            }
            let l = local.get(&id).copied().unwrap_or(math::IDENTITY);
            let m = match parents.get(&id) {
                Some(p) if depth < 1000 => math::mat4_mul(&go(parents, *p, local, world, depth + 1), &l),
                _ => l,
            };
            world.insert(id, m);
            m
        }
        for o in &s.objects {
            go(&parents, o.id, &local, &mut world, 0);
        }
        world
    }
}

/// One placed mesh object.
#[derive(Debug)]
pub struct Inst {
    pub id: Id,
    pub name: String,
    pub mesh: Arc<MeshGeo>,
    /// Mesh -> world (identity for skinned meshes, whose geometry is already in world space).
    pub m: Mat4,
    pub inv: Mat4,
    /// Exact world bounds (all vertices transformed).
    pub bb: Aabb,
    /// Per primitive: see-through material (transmission >= 0.5 or alpha blend with alpha < 0.5).
    pub clear: Vec<bool>,
    /// Mirroring matrix (negative determinant): winding flips.
    pub flip: bool,
    /// The camera does not see it (`camera=off`): it only shades, or shows in mirrors.
    pub unseen: bool,
}

/// Ray filters.
#[derive(Clone, Copy, Debug, Default)]
pub struct RayOpts {
    /// Instance to ignore.
    pub skip: Option<usize>,
    /// Ignore see-through materials.
    pub opaque_only: bool,
    /// Only front faces (surfaces facing the ray origin).
    pub front_only: bool,
    /// Pass through what the camera does not see (`camera=off`).
    pub seen_only: bool,
}

impl RayOpts {
    /// What a camera sees: all but the things of `camera=off`.
    pub const SEEN: RayOpts = RayOpts {
        skip: None,
        opaque_only: false,
        front_only: false,
        seen_only: true,
    };
}

impl Inst {
    /// World-space vertices (every `step`-th).
    ///
    /// ```
    /// # use kiln_oracle::*;
    /// let g = std::sync::Arc::new(MeshGeo::from_data(&kiln_io::prim::build(&kiln_ir::Prim::Cube { size: 2.0 })));
    /// let i = Inst { id: kiln_ir::Id(1), name: "c".into(), bb: g.bb, mesh: g, m: kiln_ir::math::IDENTITY, inv: kiln_ir::math::IDENTITY, clear: vec![], flip: false, unseen: false };
    /// assert_eq!(i.world_verts(1).len(), i.mesh.verts.len());
    /// ```
    pub fn world_verts(&self, step: usize) -> Vec<V3> {
        self.mesh
            .verts
            .iter()
            .step_by(step.max(1))
            .map(|v| xform(&self.m, *v))
            .collect()
    }

    /// The vertices of [`Inst::world_verts`] that are in the world box `q`, in the same order, with some around it.
    /// Quick for a small part of a big mesh.
    ///
    /// ```
    /// # use kiln_oracle::*;
    /// let s = kiln_lang::parse("kiln 1\nscene s\nmesh b sphere r=1\nobj B mesh=b pos=5,0,0 rot=20,0,30 scale=2\n").unwrap();
    /// let g = Geo::build(&s, &Anim::default(), &mut MeshCache::new("."), 0);
    /// let i = &g.insts[0];
    /// let top = |v: Vec<[f32; 3]>| v.into_iter().filter(|p| p[2] > 1.9).collect::<Vec<_>>();
    /// let q = Aabb { min: [i.bb.min[0], i.bb.min[1], 1.9], max: i.bb.max };
    /// assert_eq!(top(i.verts_near(&q)), top(i.world_verts(1)));
    /// assert!(i.verts_near(&q).len() < i.mesh.verts.len());
    /// ```
    pub fn verts_near(&self, q: &Aabb) -> Vec<V3> {
        if q.is_empty() {
            return vec![];
        }
        let mut here = q.transform(&self.inv);
        if !here.min.iter().chain(&here.max).all(|x| x.is_finite()) {
            return self.world_verts(1);
        }
        for k in 0..3 {
            // what rounding does to a far corner
            let more = 1e-5 * (1.0 + here.min[k].abs().max(here.max[k].abs()));
            (here.min[k], here.max[k]) = (here.min[k] - more, here.max[k] + more);
        }
        let mut at = self.mesh.loose.clone();
        self.mesh.bvh().query(&here, &mut |t| at.extend(self.mesh.idx[t]));
        at.sort_unstable();
        at.dedup();
        at.iter().map(|&i| xform(&self.m, self.mesh.verts[i as usize])).collect()
    }

    /// Closest hit in world space (`t` along the world ray; `d` need not be unit).
    /// `opts.skip` is ignored here.
    ///
    /// ```
    /// # use kiln_oracle::*;
    /// let g = std::sync::Arc::new(MeshGeo::from_data(&kiln_io::prim::build(&kiln_ir::Prim::Cube { size: 2.0 })));
    /// let i = Inst { id: kiln_ir::Id(1), name: "c".into(), bb: g.bb, mesh: g, m: kiln_ir::math::IDENTITY, inv: kiln_ir::math::IDENTITY, clear: vec![], flip: false, unseen: false };
    /// let front = geo::RayOpts { front_only: true, ..Default::default() };
    /// assert_eq!(i.ray([0.0, 0.0, 5.0], [0.0, 0.0, -1.0], 100.0, front), Some(4.0));
    /// assert_eq!(i.ray([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], 100.0, front), None);
    /// ```
    pub fn ray(&self, o: V3, d: V3, tmax: f32, opts: RayOpts) -> Option<f32> {
        self.bb.ray(o, [1.0 / d[0], 1.0 / d[1], 1.0 / d[2]], tmax)?;
        let lo = xform(&self.inv, o);
        let ld = xdir(&self.inv, d);
        let tris = &self.mesh.tris;
        let prim = &self.mesh.prim;
        let clear = &self.clear;
        let flip = self.flip;
        self.mesh
            .bvh()
            .ray(lo, ld, tmax, &mut |i, tm| {
                if opts.opaque_only && clear.get(prim[i] as usize).copied().unwrap_or(false) {
                    return None;
                }
                if opts.front_only {
                    let (t, front) = ray_tri_side(lo, ld, &tris[i], tm)?;
                    return (front != flip).then_some(t);
                }
                ray_tri(lo, ld, &tris[i], tm)
            })
            .map(|(_, t)| t)
    }
}

/// Scene geometry at one frame.
#[derive(Debug)]
pub struct Geo {
    pub frame: i32,
    pub insts: Vec<Inst>,
    /// World matrices of every object (cameras, lights, empties too).
    pub world: HashMap<Id, Mat4>,
    top: Bvh,
    pub warnings: Vec<String>,
}

fn see_through(m: &Material) -> bool {
    m.transmission >= 0.5 || (m.alpha == AlphaMode::Blend && m.base[3] < 0.5)
}

impl Geo {
    /// Place every visible mesh object at `frame`.
    ///
    /// ```
    /// let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj A mesh=box pos=0,0,0.5\n").unwrap();
    /// let mut c = kiln_oracle::MeshCache::new(".");
    /// let a = kiln_oracle::Anim::default();
    /// let g = kiln_oracle::Geo::build(&s, &a, &mut c, 0);
    /// assert_eq!(g.insts[0].bb.min[2], 0.0);
    /// ```
    pub fn build(s: &Scene, anim: &Anim, cache: &mut MeshCache, frame: i32) -> Geo {
        let world = anim.pose(s, frame as f32);
        let mut insts = vec![];
        let mut warnings = vec![];
        let mats: HashMap<Id, &Material> = s.materials.iter().map(|m| (m.id, m)).collect();
        let shown = s.objects.iter().filter_map(|o| {
            let ObjKind::Mesh(mi) = &o.kind else { return None };
            o.shown(anim.value(o.id, Prop::Vis, frame as f32)).then_some((o, mi, s.mesh(mi.mesh)?))
        });
        let shown: Vec<_> = shown.collect();
        let mut kinds = std::collections::HashSet::new();
        cache.ready(shown.iter().map(|x| x.2).filter(|m| kinds.insert(m.id)));
        for (o, mi, mesh) in shown {
            let g = match cache.get(mesh) {
                Ok(g) => g,
                Err(e) => {
                    warnings.push(e);
                    continue;
                }
            };
            let clear: Vec<bool> = s
                .obj_mats(o)
                .iter()
                .map(|id| mats.get(id).is_some_and(|m| see_through(m)))
                .collect();
            let m = world.get(&o.id).copied().unwrap_or(math::IDENTITY);
            let (geo, m) = match (
                &g.skin,
                mi.skin.and_then(|k| s.skins.iter().find(|x| x.id == k)),
            ) {
                (Some((j, w)), Some(skin)) => match skinned(s, skin, &world, cache, &g, j, w) {
                    Ok(d) => (Arc::new(d), math::IDENTITY),
                    Err(e) => {
                        warnings.push(format!("{}: skinning skipped ({e})", o.name));
                        (g.clone(), m)
                    }
                },
                _ => (g.clone(), m),
            };
            let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
            insts.push(Inst {
                id: o.id,
                name: o.name.clone(),
                mesh: geo,
                m,
                inv: inverse(&m),
                bb: Aabb::EMPTY,
                clear,
                flip: det < 0.0,
                unseen: !o.camera || o.backdrop(),
            });
        }
        world_boxes(&mut insts, &mut cache.boxes);
        cache.settle(s);
        let top = Bvh::build(&insts.iter().map(|i| i.bb).collect::<Vec<_>>());
        Geo {
            frame,
            insts,
            world,
            top,
            warnings,
        }
    }

    /// Geometry of instances a caller placed itself (`world` stays empty).
    ///
    /// ```
    /// # use kiln_oracle::*;
    /// let g = std::sync::Arc::new(MeshGeo::from_data(&kiln_io::prim::build(&kiln_ir::Prim::Cube { size: 2.0 })));
    /// let i = Inst { id: kiln_ir::Id(1), name: "c".into(), bb: g.bb, mesh: g, m: kiln_ir::math::IDENTITY, inv: kiln_ir::math::IDENTITY, clear: vec![], flip: false, unseen: false };
    /// let geo = Geo::from_insts(0, vec![i]);
    /// assert_eq!(geo.ray([0.0, 0.0, 5.0], [0.0, 0.0, -1.0], 100.0, RayOpts::default()), Some((0, 4.0)));
    /// ```
    pub fn from_insts(frame: i32, insts: Vec<Inst>) -> Geo {
        let top = Bvh::build(&insts.iter().map(|i| i.bb).collect::<Vec<_>>());
        Geo {
            frame,
            insts,
            world: HashMap::new(),
            top,
            warnings: vec![],
        }
    }

    /// Index of an object's instance.
    pub fn inst(&self, id: Id) -> Option<usize> {
        self.insts.iter().position(|i| i.id == id)
    }

    /// Closest hit over all instances: `(instance, t)`.
    pub fn ray(&self, o: V3, d: V3, tmax: f32, opts: RayOpts) -> Option<(usize, f32)> {
        let insts = &self.insts;
        self.top.ray(o, d, tmax, &mut |i, tm| {
            if Some(i) == opts.skip || (opts.seen_only && insts[i].unseen) {
                return None;
            }
            insts[i].ray(o, d, tm, opts)
        })
    }

    /// Instances whose bounds overlap `bb` (touching counts).
    pub fn near(&self, bb: &Aabb) -> Vec<usize> {
        let mut v = vec![];
        self.top.query(bb, &mut |i| v.push(i));
        v.sort_unstable();
        v
    }
}

/// Linear blend skinning of a mesh into world space at the pose in `world`.
fn skinned(
    s: &Scene,
    skin: &Skin,
    world: &HashMap<Id, Mat4>,
    cache: &mut MeshCache,
    g: &MeshGeo,
    joints: &[[u16; 4]],
    weights: &[[f32; 4]],
) -> Result<MeshGeo, String> {
    let ibm = kiln_io::load::skin_ibm(s, skin, &mut cache.assets).map_err(|e| e.to_string())?;
    let jm: Vec<Mat4> = skin
        .joints
        .iter()
        .zip(ibm.iter())
        .map(|(j, b)| math::mat4_mul(&world.get(j).copied().unwrap_or(math::IDENTITY), b))
        .collect();
    let mut verts = Vec::with_capacity(g.verts.len());
    for (i, v) in g.verts.iter().enumerate() {
        let (j, w) = (joints[i], weights[i]);
        let mut acc = [0f32; 3];
        let mut tw = 0f32;
        for k in 0..4 {
            if w[k] <= 0.0 {
                continue;
            }
            let Some(m) = jm.get(j[k] as usize) else {
                continue;
            };
            let p = xform(m, *v);
            for a in 0..3 {
                acc[a] += p[a] * w[k];
            }
            tw += w[k];
        }
        verts.push(if tw > 0.0 {
            [acc[0] / tw, acc[1] / tw, acc[2] / tw]
        } else {
            *v
        });
    }
    let tris: Vec<[V3; 3]> = g.idx.iter().map(|k| k.map(|i| verts[i as usize])).collect();
    Ok(MeshGeo {
        bvh: OnceLock::new(),
        blocks: OnceLock::new(),
        bb: Aabb::of(&verts),
        prim: g.prim.clone(),
        idx: g.idx.clone(),
        loose: g.loose.clone(),
        tris,
        verts,
        skin: None,
    })
}

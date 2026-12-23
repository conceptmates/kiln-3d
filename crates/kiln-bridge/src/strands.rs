//! `strands <obj> ...` lines in Blender: round strands become hair curves with a Principled Hair BSDF, blades a mesh of
//! ribbons with the object's kind of material. Grown by [`kiln_ir::strands`], so Blender gets the strands Kiln draws.
use serde_json::json;

use kiln_ir::strands::{blades, grow_scaled, ramp, share, stretch, Skin, Strands};
use kiln_ir::{Id, MeshData, MeshSrc, ObjKind, Object, Scene};

use super::{abs_file, call, fnv, write_atomic, BridgeError, Cx};

/// `Err`: the mesh or a `map=` cannot be read (Kiln's own renderers stop there too).
pub(super) fn calls(cx: &mut Cx, o: &Object, out: &mut String) -> Result<(), BridgeError> {
    let ObjKind::Mesh(mi) = &o.kind else { return Ok(()) };
    if o.strands.is_empty() {
        return Ok(());
    }
    let bad = |e: String| BridgeError::Compile { msg: format!("strands on {}: {e}", o.name) };
    let Some(me) = cx.s.meshes.iter().find(|m| m.id == mi.mesh) else { return Ok(()) };
    let md: MeshData = match &me.src {
        MeshSrc::Prim(p) => kiln_io::prim::build(p),
        MeshSrc::Inline(d) => (**d).clone(),
        MeshSrc::Ref(r) => {
            let mut r = r.clone();
            r.file = abs_file(&cx.plan.base, &r.file);
            kiln_io::load::mesh_data(&mut cx.assets, &r).map_err(|e| bad(e.to_string()))?
        }
    };
    let scale = cx.s.world_matrices().get(&o.id).map_or([1.0; 3], stretch);
    let tris: Vec<Vec<[u32; 3]>> = md
        .prims
        .iter()
        .map(|p| {
            let all: Vec<u32> = (0..p.positions.len() as u32).collect();
            let idx = if p.indices.is_empty() { &all } else { &p.indices };
            idx.as_chunks::<3>().0.to_vec()
        })
        .collect();
    let skins: Vec<Skin> = md
        .prims
        .iter()
        .zip(&tris)
        .map(|(p, t)| Skin { positions: &p.positions, normals: &p.normals, uvs: &p.uv0, tris: t })
        .collect();
    let rest: Vec<f32> = md.prims.iter().flat_map(|p| p.positions.iter().flatten().copied()).collect();
    for (i, s) in o.strands.iter().enumerate() {
        let map = match &s.map {
            None => None,
            Some(r) => {
                let mut r = r.clone();
                r.file = abs_file(&cx.plan.base, &r.file);
                Some(kiln_io::mask::Mask::load(&mut cx.assets, &r).map_err(bad)?)
            }
        };
        // Every part of the body wears its own material: one object in Blender for each.
        let mut worn: Vec<(Option<Id>, usize, Bin)> = vec![];
        let (mut first, segs) = (0u32, s.segs.clamp(2, 15) as usize);
        for (part, (count, skin)) in share(s.count, &skins).into_iter().zip(&skins).enumerate() {
            let g = grow_scaled(&Strands { count, ..s.clone() }, skin, scale, &|uv| map.as_ref().map_or(1.0, |m| m.at(uv)));
            let from = first;
            first += skin.positions.len() as u32;
            if g.roots.is_empty() {
                continue;
            }
            let mat = s.mat.or_else(|| of_part(&o.mats, part)).or_else(|| of_part(&me.mats, part));
            let at = match worn.iter().position(|w| w.0 == mat && (mat.is_some() || w.1 == part)) {
                Some(k) => k,
                None => {
                    worn.push((mat, part, Bin::default()));
                    worn.len() - 1
                }
            };
            let b = &mut worn[at].2;
            for r in &g.roots {
                b.uv.extend(r.uv);
                b.bary.extend(r.bary);
                b.tri.extend(skin.tris[r.tri as usize].map(|v| v + from));
            }
            if s.blade {
                let base = (b.pos.len() / 3) as u32;
                let (p, c, f) = blades(s, &g);
                b.pos.extend(p.iter().flatten());
                b.shade.extend(c);
                b.faces.extend(f.iter().flatten().map(|i| i + base));
                continue;
            }
            b.pos.extend(g.points.iter().flatten());
            for r in &g.roots {
                for k in 0..=segs {
                    let t = k as f32 / segs as f32;
                    b.rad.push(0.5 * r.width * kiln_ir::strands::taper(t));
                    b.shade.push(r.shade * ramp(s, t));
                }
            }
        }
        if worn.is_empty() {
            cx.notes.push(format!("strands on {}: no strand grows (check map=, near= and ground=)", o.name));
        }
        for (k, (mat, part, b)) in worn.iter().enumerate() {
            let all = b.bytes(segs + 1, s.blade, &rest);
            let path = cx.images.dir.join(format!("strands-{:08x}.bin", fnv(&all)));
            if !path.exists() {
                let made = std::fs::create_dir_all(&cx.images.dir)
                    .and_then(|_| write_atomic(&path, &all).map_err(std::io::Error::other));
                made.map_err(|e| bad(e.to_string()))?;
            }
            let look = match mat.and_then(|m| cx.s.material(m)) {
                Some(m) => json!({"mat": m.name, "color": &m.base[..3], "rough": m.rough}),
                None => json!({"part": part}),
            };
            let name = if k == 0 { format!("{}.strands{i}", o.name) } else { format!("{}.strands{i}.{k}", o.name) };
            out.push_str(&call("strands", &[json!(name), json!(o.name), json!(path.to_string_lossy()), look]));
        }
    }
    Ok(())
}

/// The material of a part: one for all of them, or one each.
pub(super) fn of_part(mats: &[Id], part: usize) -> Option<Id> {
    mats.get(part).or(mats.first()).copied()
}

/// The object whose strands are drawn with material `m`.
pub(super) fn wearer(s: &Scene, m: Id) -> Option<&str> {
    let wears = |o: &&Object| {
        let ObjKind::Mesh(mi) = &o.kind else { return false };
        let own = || o.mats.contains(&m) || s.meshes.iter().any(|me| me.id == mi.mesh && me.mats.contains(&m));
        o.strands.iter().any(|x| x.mat == Some(m) || x.mat.is_none() && own())
    };
    s.objects.iter().find(wears).map(|o| o.name.as_str())
}

/// The numbers of one `strands(...)` call, per strand and per point.
#[derive(Default)]
struct Bin {
    pos: Vec<f32>,
    shade: Vec<f32>,
    /// Round strands only.
    rad: Vec<f32>,
    /// Blades only.
    faces: Vec<u32>,
    uv: Vec<f32>,
    /// Where on which triangle of the body each strand is rooted.
    bary: Vec<f32>,
    tri: Vec<u32>,
}

impl Bin {
    fn bytes(&self, points: usize, blade: bool, rest: &[f32]) -> Vec<u8> {
        let head = json!({"n": self.tri.len() / 3, "points": points, "verts": self.pos.len() / 3,
                          "faces": self.faces.len() / 3, "rest": rest.len() / 3, "blade": blade});
        let h = head.to_string().into_bytes();
        let mut all = (h.len() as u32).to_le_bytes().to_vec();
        all.extend(&h);
        for v in [&self.pos[..], &self.shade, &self.rad, &self.uv, &self.bary, rest] {
            v.iter().for_each(|x| all.extend(x.to_le_bytes()));
        }
        for v in [&self.faces, &self.tri] {
            v.iter().for_each(|x| all.extend(x.to_le_bytes()));
        }
        all
    }
}

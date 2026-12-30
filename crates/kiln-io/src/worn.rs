//! What clothes on a skeleton have to know of the body under them ([`kiln_phys::worn`]): its skin, its joints, and where the
//! bones take those.
//!
//! A mesh `mesh:Top` of a file may have a simpler one beside it, `mesh:Top_sim`: that one is simulated in its place. A file may
//! have a whole body for its clothes to lie on, `mesh:Body_sim`. `add part=person` writes both. Without them a mesh is
//! simulated, and lain on, as it is drawn.
use crate::glb::Assets;
use crate::rig::{pose_arm, to_ir, RigCache};
use crate::{load, Error};
use kiln_ir::math::{self, Mat4};
use kiln_ir::{AssetRef, Id, MeshData, MeshSrc, ObjKind, Object, Scene, Track};
use kiln_phys::setup::{span, worn, Hier};
use kiln_phys::worn::{per_frame, Dress, Figure, Skinned};
use std::sync::Arc;

/// `d` in other axes, its joints under other numbers. A joint that is no bone moves nothing.
fn fit(mut d: MeshData, to: &Mat4, map: &[Option<u16>]) -> MeshData {
    let turn = |v: [f32; 3]| -> [f32; 3] { std::array::from_fn(|r| (0..3).map(|c| to[r][c] * f64::from(v[c])).sum::<f64>() as f32) };
    let unit = |v: [f32; 3]| {
        let l = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
        v.map(|x| x / l)
    };
    for p in &mut d.prims {
        for v in &mut p.positions {
            *v = math::mat4_point(to, v.map(f64::from)).map(|x| x as f32);
        }
        p.normals.iter_mut().for_each(|n| *n = unit(turn(*n)));
        for t in &mut p.targets {
            t.positions.iter_mut().for_each(|v| *v = turn(*v));
        }
        for (j, w) in p.joints.iter_mut().zip(&mut p.weights) {
            for (j, w) in j.iter_mut().zip(w) {
                match map.get(*j as usize).copied().flatten() {
                    Some(b) => *j = b,
                    None => (*j, *w) = (0, 0.0),
                }
            }
        }
    }
    d
}

/// The bodies of `s` that wear cloth, over the whole simulation, and their clothes.
pub(crate) fn dressed(s: &Scene, tracks: &[Track], assets: &mut Assets) -> Result<(Vec<Arc<Figure>>, Vec<Dress>), Error> {
    let (mut figures, mut dress) = (vec![], vec![]);
    let wears = |a: &&Object| s.objects.iter().any(|o| worn(o) && o.armature == Some(a.id));
    let arms: Vec<&Object> = s.objects.iter().filter(wears).collect();
    if arms.is_empty() {
        return Ok((figures, dress));
    }
    let per = per_frame(f64::from(s.timeline.fps).max(1e-3));
    let [start, end] = span(s);
    let many = (end - start).max(0) as usize * per + 1;
    let sample = |t: &Track, f: f32| crate::extras::sample_at(t, f, s.timeline.fps);
    let h = Hier::new(s, tracks, &sample);
    let world = |id: Id, f: f64| h.world(id, f, &|_| None);
    let rest = s.world_matrices();
    let (dir, mut cache) = (assets.base.clone(), RigCache::default());
    for arm in arms {
        // the armature and what its lines look at
        let looks = |x: &Object| arm.rig.iter().any(|l| (l.starts_with("ik ") || l.starts_with("con ")) && l.contains(x.name.as_str()));
        let need: Vec<Id> = s.objects.iter().filter(|x| x.id == arm.id || looks(x)).map(|x| x.id).collect();
        let at = |k: usize| {
            let f = f64::from(start) + k as f64 / per as f64;
            let worlds = need.iter().map(|i| (*i, world(*i, f))).collect();
            pose_arm(s, &worlds, arm, f as f32).map_err(|e| Error::Phys(format!("rig {}: {e}", arm.name)))
        };
        let first = at(0)?;
        let bones = &first.rig.arm.bones;
        let place = to_ir(&first.world);
        // an armature in other units: cloth is cut in metres
        let size = (math::mat4_decompose(&place).2.iter().map(|v| v.abs()).sum::<f64>() / 3.0).max(1e-9);
        let scale = |k: f64| math::trs_to_mat4([0.0; 3], [0.0, 0.0, 0.0, 1.0], [k; 3]);
        let mut poses = Vec::with_capacity(many);
        for k in 0..many {
            let p = at(k)?;
            let w = to_ir(&p.world);
            let bone = |d| math::mat4_mul(&math::mat4_mul(&w, &to_ir(d)), &scale(1.0 / size));
            poses.push(p.pose.deform.iter().map(bone).chain([math::mat4_mul(&w, &scale(1.0 / size))]).collect());
        }
        let into = math::mat4_mul(&scale(size), &math::mat4_affine_inverse(&place).unwrap_or(math::IDENTITY));

        let mut body = MeshData::default();
        // the files whose whole body is in it
        let mut whole: Vec<&str> = vec![];
        let on = |o: &&Object| o.armature == Some(arm.id) && (o.visible || worn(o));
        for o in s.objects.iter().filter(on) {
            let Some((data, names)) = cache.mesh(s, &dir, o, rest.get(&o.id).unwrap_or(&math::IDENTITY)) else { continue };
            let map: Vec<Option<u16>> = names.iter().map(|n| first.rig.arm.find(n).map(|i| i as u16)).collect();
            let to = math::mat4_mul(&into, &world(o.id, f64::from(start)));
            let ObjKind::Mesh(mi) = &o.kind else { continue };
            let from = match s.mesh(mi.mesh).map(|m| &m.src) {
                Some(MeshSrc::Ref(r)) if r.frag.starts_with("mesh:") => Some(r),
                _ => None,
            };
            let mut beside = |frag: String| load::mesh_data(assets, &AssetRef { file: from?.file.clone(), frag }).ok();
            if let Some(r) = from.filter(|r| !whole.contains(&r.file.as_str())) {
                if let Some(d) = beside("mesh:Body_sim".into()) {
                    body.prims.extend(fit(d, &to, &map).prims);
                    whole.push(&r.file);
                }
            }
            let sim = from.and_then(|r| beside(format!("{}_sim", r.frag)));
            if worn(o) {
                let cage = sim.map(|d| fit(d, &to, &map));
                dress.push(Dress { id: o.id, figure: figures.len(), data: fit(data, &to, &map), cage });
            } else if let Some(d) = sim {
                body.prims.extend(fit(d, &to, &map).prims);
            } else if from.is_none_or(|r| !whole.contains(&r.file.as_str())) {
                body.prims.extend(fit(data, &to, &map).prims);
            }
        }
        let own = bones.len() as u16;
        figures.push(Arc::new(Figure {
            skin: Skinned::new(&body, own).0,
            parent: bones.iter().map(|b| b.parent).chain([None]).collect(),
            bind: bones.iter().map(|b| math::mat4_mul(&scale(size), &to_ir(&b.arm_mat))).chain([math::IDENTITY]).collect(),
            poses,
        }));
    }
    Ok((figures, dress))
}

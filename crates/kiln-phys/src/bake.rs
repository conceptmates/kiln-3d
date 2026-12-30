//! Simulated motion -> plain IR.
use crate::rigid::unpack;
use crate::setup::{mat_of, Hier, Setup};
use crate::{Host, Motion, Report};
use kiln_ir::math::{self, Mat4};
use kiln_ir::phys::BodyKind;
use kiln_ir::*;
use std::collections::{HashMap, HashSet};

/// Positions and normals of one frame.
type Frame = (Vec<[f32; 3]>, Vec<[f32; 3]>);

/// Name of the clip holding the baked tracks.
pub const CLIP: &str = "physics";
/// Cloth frames whose vertices all lie this close (m) to the line between their neighbours are not stored.
pub const TOL: f32 = 1e-4;
/// Longest run of dropped cloth frames.
const SPAN: usize = 32;

/// Keep the ends of constant runs.
fn thin(times: Vec<f32>, vals: Vec<f32>, w: usize) -> (Vec<f32>, Vec<f32>) {
    let n = times.len();
    let v = |i: usize| &vals[i * w..(i + 1) * w];
    let keep: Vec<usize> = (0..n)
        .filter(|&i| i == 0 || v(i) != v(i - 1) || (i + 1 < n && v(i) != v(i + 1)))
        .collect();
    (
        keep.iter().map(|&i| times[i]).collect(),
        keep.iter().flat_map(|&i| v(i).iter().copied()).collect(),
    )
}

/// Frames to keep of a cloth so that the others are within [`TOL`] of the straight line between them.
fn cloth_keys(fr: &[Vec<[f32; 3]>], scale: f32) -> Vec<usize> {
    let tol = TOL / scale.max(1e-9);
    let n = fr.len();
    let mut keys = vec![0];
    let mut a = 0;
    while a + 1 < n {
        let mut b = a + 1;
        while b + 1 < n && b + 1 - a <= SPAN {
            let c = b + 1;
            let ok = (a + 1..c).all(|m| {
                let t = (m - a) as f32 / (c - a) as f32;
                fr[m].iter().zip(&fr[a]).zip(&fr[c]).all(|((m, a), c)| {
                    (0..3).all(|i| (a[i] + (c[i] - a[i]) * t - m[i]).abs() <= tol)
                })
            });
            if !ok {
                break;
            }
            b = c;
        }
        keys.push(b);
        a = b;
    }
    keys
}

fn uniform(m: &Mat4) -> bool {
    let c = |i: usize| (0..3).map(|k| m[k][i] * m[k][i]).sum::<f64>().sqrt();
    let dot = |i: usize, j: usize| (0..3).map(|k| m[k][i] * m[k][j]).sum::<f64>();
    let (a, b, d) = (c(0), c(1), c(2));
    let mx = a.max(b).max(d);
    (a - b).abs().max((b - d).abs()) <= 1e-5 * mx
        && dot(0, 1).abs().max(dot(1, 2).abs()).max(dot(0, 2).abs()) <= 1e-5 * mx * mx
}

/// Put baked tracks into a clip of their own (all clips play at once).
pub fn add_tracks(out: &mut Scene, tracks: Vec<Track>) {
    if !tracks.is_empty() {
        let id = out.alloc_id();
        let mut name = CLIP.to_string();
        while out.clips.iter().any(|c| c.name == name) {
            name.push('_');
        }
        out.clips.push(Clip {
            id,
            name,
            src: None,
            bind: vec![],
            tracks,
            extras: Extras::new(),
        });
    }
}

/// The scene with the motion baked in and every physics line removed.
pub fn apply(s: &Scene, host: &Host, set: &Setup, m: &Motion, rep: &mut Report) -> Scene {
    let mut out = s.clone();
    out.physics = None;
    out.objects.iter_mut().for_each(|o| o.phys = None);
    let h = Hier::new(s, &host.tracks, host.sample);
    let act: HashMap<Id, usize> = set
        .actives()
        .enumerate()
        .map(|(k, (_, b))| (b.id, k))
        .collect();
    let scale: HashMap<Id, [[f64; 3]; 3]> = set.actives().map(|(_, b)| (b.id, b.scale)).collect();
    let nf = set.frames();
    let over = |f: usize| {
        let (act, scale) = (&act, &scale);
        move |id: Id| {
            act.get(&id)
                .map(|k| mat_of(&unpack(&m.bodies[*k][f.min(nf - 1)]), &scale[&id]))
        }
    };
    let mut tracks: Vec<Track> = vec![];
    let mut free: HashSet<Id> = HashSet::new();
    let times: Vec<f32> = (0..nf).map(|f| (set.start + f as i32) as f32).collect();
    for (_, b) in set.actives() {
        let Some(o) = s.object(b.id) else { continue };
        // a parent with uneven scale cannot carry a rotating child as location + rotation + scale
        let mut parent = o.parent;
        if let Some(p) = parent {
            let mut at = Some(p);
            while let Some(i) = at {
                if !uniform(&h.world(i, set.start as f64, &over(0))) {
                    parent = None;
                }
                at = s.object(i).and_then(|o| o.parent);
            }
            if parent.is_none() {
                free.insert(b.id);
                rep.notes.push(format!(
                    "'{}' is baked without its parent (the parent's scale is not uniform)",
                    b.name
                ));
            }
        }
        let (mut pos, mut quat) = (vec![], vec![]);
        let mut last: Option<[f64; 4]> = None;
        for f in 0..nf {
            let w = over(f)(b.id).unwrap_or(math::IDENTITY);
            let l = match parent {
                Some(p) => {
                    let pw = h.world(p, (set.start + f as i32) as f64, &over(f));
                    math::mat4_mul(
                        &math::mat4_affine_inverse(&pw).unwrap_or(math::IDENTITY),
                        &w,
                    )
                }
                None => w,
            };
            let (t, q, sc) = math::mat4_decompose(&l);
            let mut q = math::quat_normalize(q);
            if last.is_some_and(|p| (0..4).map(|i| p[i] * q[i]).sum::<f64>() < 0.0) {
                q = q.map(|x| -x);
            }
            last = Some(q);
            pos.extend(t.map(|x| x as f32));
            quat.extend(q.map(|x| x as f32));
            if f == 0 {
                if let Some(o) = out.object_mut(b.id) {
                    o.parent = parent;
                    if free.contains(&b.id) {
                        o.xf.scale = sc.map(|x| x as f32);
                    }
                    o.xf.pos = t.map(|x| x as f32);
                    o.xf.rot = math::quat_to_euler(q).map(|x| x as f32);
                }
            }
        }
        for (prop, v, w) in [(Prop::Pos, pos, 3), (Prop::Quat, quat, 4)] {
            let (times, values) = thin(times.clone(), v, w);
            tracks.push(Track {
                target: b.id,
                prop,
                interp: Interp::Linear,
                times,
                values,
            });
        }
    }
    let mut drop: Vec<(Id, Prop)> = act
        .keys()
        .flat_map(|i| [(*i, Prop::Pos), (*i, Prop::Rot)])
        .collect();
    drop.extend(free.iter().map(|i| (*i, Prop::Scale)));
    let soft = set.softs.iter().map(|s| &s.base);
    for (c, fr) in set.cloths.iter().chain(soft).zip(&m.cloths) {
        let Some(o) = s.object(c.id) else { continue };
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        let Some(src) = s.mesh(mi.mesh) else { continue };
        let w = h.world(c.id, set.start as f64, &over(0));
        let sc = (0..3)
            .map(|i| (0..3).map(|k| w[k][i] * w[k][i]).sum::<f64>().sqrt())
            .fold(0.0, f64::max);
        let keys = cloth_keys(fr, sc as f32);
        // tangents only where a material reads them
        let slots = src
            .mats
            .iter()
            .chain(&o.mats)
            .filter_map(|i| s.material(*i));
        let tan = slots.into_iter().any(|m| {
            m.aniso != 0.0
                || m.tex(TexSlot::Normal).is_some()
                || m.tex(TexSlot::ClearcoatNormal).is_some()
        });
        let mut data = c.mesh.data.clone();
        let mut rest: Option<Frame> = None;
        for &k in &keys {
            let p = &fr[k];
            let n = c.mesh.normals(p);
            let t = if tan { c.mesh.tangents(p, &n) } else { vec![] };
            let mut at = 0;
            for pr in &mut data.prims {
                let r = at..at + pr.positions.len();
                at = r.end;
                match &rest {
                    None => {
                        pr.positions = p[r.clone()].to_vec();
                        pr.normals = n[r.clone()].to_vec();
                        if t.is_empty() {
                            pr.tangents.clear();
                        } else {
                            // mirrored UVs keep the handedness the mesh had
                            let hand = |i: usize| pr.tangents.get(i).map_or(1.0, |t| t[3]);
                            pr.tangents = r
                                .clone()
                                .enumerate()
                                .map(|(i, j)| [t[j][0], t[j][1], t[j][2], hand(i)])
                                .collect();
                        }
                    }
                    Some((n0, t0)) => {
                        let sub = |a: &[[f32; 3]], b: &[[f32; 3]]| -> Vec<[f32; 3]> {
                            a.iter()
                                .zip(b)
                                .map(|(a, b)| [a[0] - b[0], a[1] - b[1], a[2] - b[2]])
                                .collect()
                        };
                        pr.targets.push(MorphData {
                            positions: sub(&p[r.clone()], &pr.positions),
                            normals: sub(&n[r.clone()], &n0[r.clone()]),
                            tangents: if t.is_empty() {
                                vec![]
                            } else {
                                sub(&t[r.clone()], &t0[r.clone()])
                            },
                        });
                    }
                }
            }
            if rest.is_none() {
                rest = Some((n, t));
            }
        }
        let nt = keys.len() - 1;
        let id = out.alloc_id();
        let mut name = format!("{}.cloth", o.name);
        while out.meshes.iter().any(|m| m.name == name) {
            name.push('_');
        }
        out.meshes.push(Mesh {
            id,
            name,
            src: MeshSrc::Inline(Box::new(data)),
            mats: src.mats.clone(),
            targets: keys[1..]
                .iter()
                .map(|k| format!("f{}", set.start + *k as i32))
                .collect(),
            extras: Extras::new(),
        });
        if let Some(ObjKind::Mesh(mi)) = out.object_mut(c.id).map(|o| &mut o.kind) {
            mi.mesh = id;
            mi.skin = None;
            mi.morph = vec![0.0; nt];
        }
        drop.push((c.id, Prop::Morph));
        if nt > 0 {
            let mut values = vec![0.0; nt * keys.len()];
            (0..nt).for_each(|k| values[(k + 1) * nt + k] = 1.0);
            tracks.push(Track {
                target: c.id,
                prop: Prop::Morph,
                interp: Interp::Linear,
                times: keys.iter().map(|k| times[*k]).collect(),
                values,
            });
        }
    }
    let first = set.cloths.len() + set.softs.len();
    for (w, fr) in set.worn.iter().zip(m.cloths.iter().skip(first)) {
        if let Some(o) = out.object_mut(w.base.id) {
            o.worn = Some(std::sync::Arc::new(kiln_ir::worn::Worn {
                start: set.start,
                frames: fr.clone(),
                tris: w.piece.skin.f.clone(),
                held: w.piece.held.clone(),
            }));
        }
    }
    // the baked motion replaces the objects' own keys, in file clips too
    let gone = |t: &Track| drop.contains(&(t.target, t.prop.group()));
    if host.tracks.iter().any(gone) {
        for c in &mut out.clips {
            c.tracks.retain(|t| !gone(t));
        }
        if out.clips.iter().any(|c| c.src.is_some()) {
            // file clips are resolved in full: every clip plays at once, so one clip holds them all
            let inline: Vec<Track> = host.tracks.iter().filter(|t| !gone(t)).cloned().collect();
            let mut first = true;
            for c in &mut out.clips {
                c.src = None;
                c.bind.clear();
                c.tracks = if std::mem::take(&mut first) {
                    inline.clone()
                } else {
                    vec![]
                };
            }
        }
        out.clips
            .retain(|c| !c.tracks.is_empty() || c.src.is_some());
    }
    add_tracks(&mut out, tracks);
    debug_assert!(set
        .bodies
        .iter()
        .all(|b| b.body.kind != BodyKind::Active || act.contains_key(&b.id)));
    out
}

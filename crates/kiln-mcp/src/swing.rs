//! `!` lines for a keyed swing the stills cannot show: a part (an arm on a shoulder pivot) whose
//! swing drives it into the rest of its figure, or that the camera sees from behind or edge-on.
//!
//! Agent test v8 toon: the start scene's wave swung the left arm about the figure's side axis,
//! from straight up in across the head (`FigHead sunk 0.28 into FigArmL` at f15), on a figure
//! standing side-on to the camera. Both runs turned the figure by hand (one by parenting the keyed
//! `Figure` under a new empty), one also re-keyed the wave; the judge still wrote "waving is hard
//! to judge" and toon motion stayed 0.88 under A'. The lines here give the two edits that show
//! such a swing: `amp <pivot> x=-1` mirrors it to the other side of its rest pose, and
//! `obj <root> rot+=0,0,a` turns the whole keyed figure so the swing plane faces the stills.

use crate::review::{ang, fix, rot, still_frames, tmul};
use kiln_ir::{Id, ObjKind, Prop, Scene};
use kiln_oracle::{Anim, CamView, Geo, MeshCache, RayOpts};
use std::collections::HashMap;
use std::path::Path;

fn len3(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

/// Objects under `id` (not `id` itself).
fn below(s: &Scene, id: Id) -> Vec<Id> {
    let mut out = vec![];
    let mut todo = vec![id];
    while let Some(p) = todo.pop() {
        for o in s.objects.iter().filter(|o| o.parent == Some(p)) {
            out.push(o.id);
            todo.push(o.id);
        }
    }
    out
}

fn top(s: &Scene, mut id: Id) -> Id {
    while let Some(p) = s.object(id).and_then(|o| o.parent) {
        id = p;
    }
    id
}

fn is_mesh(s: &Scene, id: Id) -> bool {
    s.object(id)
        .is_some_and(|o| matches!(o.kind, ObjKind::Mesh(_)))
}

/// Share of `inst`'s vertices in frame that the camera sees (not behind another instance), and
/// the instance most in front of it.
fn seen(g: &Geo, cam: &CamView, i: usize) -> Option<(f64, Option<usize>)> {
    let c = cam.pos();
    let vs = g.insts[i].world_verts((g.insts[i].mesh.verts.len() / 64).max(1));
    let (mut n, mut vis) = (0usize, 0usize);
    let mut by: HashMap<usize, usize> = HashMap::new();
    for v in vs {
        let Some((u, w, _)) = cam.project(v) else {
            continue;
        };
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&w) {
            continue;
        }
        n += 1;
        let d = [v[0] - c[0], v[1] - c[1], v[2] - c[2]];
        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let dn = d.map(|x| x / dist.max(1e-6));
        match g.ray(c, dn, dist - 0.01, RayOpts::default()) {
            Some((j, _)) if j != i => *by.entry(j).or_default() += 1,
            _ => vis += 1,
        }
    }
    (n > 0).then(|| {
        let front = by.into_iter().max_by_key(|e| e.1).map(|e| e.0);
        (vis as f64 / n as f64, front)
    })
}

/// World rotation axis taking pose `a` to pose `b`.
fn axis(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [f64; 3] {
    // r = b aᵀ
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] = (0..3).map(|k| b[i][k] * a[j][k]).sum();
        }
    }
    let v = [r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]];
    let l = len3(v).max(1e-12);
    v.map(|x| x / l)
}

/// `!` lines for keyed swings the stills cannot show (module doc). `dir` loads the clips of the
/// mirrored scene the `amp x=-1` fix is checked on.
pub fn hidden_lines(
    s: &Scene,
    anim: &Anim,
    cache: &mut MeshCache,
    dir: &Path,
    stills: &[i32],
) -> String {
    let st = still_frames(s, stills);
    // a keyed rotation with meshes under it, below a figure root
    let mut cands = vec![];
    let mut ids: Vec<Id> = anim.tracks.keys().copied().collect();
    ids.sort();
    for id in ids {
        let Some(o) = s.object(id) else { continue };
        if matches!(o.kind, ObjKind::Camera(_) | ObjKind::Light(_)) || o.parent.is_none() {
            continue;
        }
        if !anim.tracks[&id]
            .iter()
            .any(|t| matches!(t.prop, Prop::Rot | Prop::Quat))
        {
            continue;
        }
        let part: Vec<Id> = below(s, id)
            .into_iter()
            .filter(|x| is_mesh(s, *x))
            .collect();
        if part.is_empty() {
            continue;
        }
        let root = top(s, id);
        let body: Vec<Id> = below(s, root)
            .into_iter()
            .chain([root])
            .filter(|x| is_mesh(s, *x) && !part.contains(x))
            .collect();
        // no body left: the part is the whole figure, and its turn reads as a turn
        if body.is_empty() {
            continue;
        }
        cands.push((id, part, root, body));
    }
    if cands.is_empty() {
        return String::new();
    }
    let (a, b) = (s.timeline.start, s.timeline.end.max(s.timeline.start + 1));
    let mut fr: Vec<i32> = (0..=12)
        .map(|i| a + (b - a) * i / 12)
        .chain(st.clone())
        .collect();
    fr.sort();
    fr.dedup();
    let geos: Vec<Geo> = fr.iter().map(|f| Geo::build(s, anim, cache, *f)).collect();
    let num = |x: f64, d: usize| kiln_oracle::report::num(x, d);
    let mut t = String::new();
    for (id, part, root, body) in cands {
        let name = |x: Id| s.object(x).map(|o| o.name.clone()).unwrap_or_default();
        // the swing in the parent's frame: the figure's own turn is not the wave
        let par = s.object(id).and_then(|o| o.parent);
        let prs: Vec<[[f64; 3]; 3]> = geos
            .iter()
            .filter_map(|g| par.and_then(|q| g.world.get(&q)).map(rot))
            .collect();
        let rs: Vec<[[f64; 3]; 3]> = geos
            .iter()
            .zip(&prs)
            .filter_map(|(g, pr)| g.world.get(&id).map(|m| tmul(pr, &rot(m))))
            .collect();
        if rs.len() != geos.len() {
            continue;
        }
        let (mut swing, mut ext) = (0.0, (0, 0));
        for i in 0..rs.len() {
            for j in i + 1..rs.len() {
                let x = ang(&rs[i], &rs[j]);
                if x > swing {
                    (swing, ext) = (x, (i, j));
                }
            }
        }
        if !(20.0..170.0).contains(&swing) {
            continue;
        }
        let pname = name(id);
        // 1. the swing drives the part into the body: the share of its vertices inside a body
        // mesh rises and falls with it (where it hangs on, a shoulder, holds a small share)
        let ins = inside(&geos, &part, &body);
        let worst = ins
            .iter()
            .map(|(j, v)| {
                let hi = v.iter().copied().fold(0.0, f64::max);
                let lo = v.iter().copied().fold(1.0, f64::min);
                (*j, hi, lo, v)
            })
            .filter(|w| w.1 >= 0.3 && w.1 - w.2 >= 0.2)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((j, hi, _, v)) = worst {
            let at: Vec<String> = v
                .iter()
                .zip(&fr)
                .filter(|x| *x.0 >= 0.8 * hi)
                .map(|x| format!("f{}", x.1))
                .take(4)
                .collect();
            let mut line = format!(
                "\n! {pname} swings {}° into {} ({}% of {} inside it at {}): the swing points into the body",
                num(swing, 0),
                name(j),
                num(hi * 100.0, 0),
                part.iter().map(|p| name(*p)).collect::<Vec<_>>().join(","),
                at.join(","),
            );
            if mirror_clears(s, anim, cache, dir, &pname, &part, &body, j, &fr, hi) {
                line += &format!(
                    "; amp {pname} x=-1 swings it out the other side{}",
                    fix(&format!("amp {pname} x=-1"))
                );
            }
            t += &line;
        }
        // 2. the stills see the part behind the body or the swing edge-on
        let mut hidden = vec![];
        let mut views = vec![];
        let mut edge = 0usize;
        let lax = axis(&rs[ext.0], &rs[ext.1]);
        let mut axes = vec![];
        for f in &st {
            let Some(k) = fr.iter().position(|x| x == f) else {
                continue;
            };
            let g = &geos[k];
            let Some(cam) = CamView::active(s, anim, &g.world, *f) else {
                continue;
            };
            let fwd = [-cam.m[0][2], -cam.m[1][2], -cam.m[2][2]];
            views.push(fwd);
            let pr = &prs[k];
            let ax: [f64; 3] = std::array::from_fn(|i| (0..3).map(|c| pr[i][c] * lax[c]).sum());
            axes.push(ax);
            // edge-on: the swing axis across the view, not along it
            if (ax[0] * fwd[0] + ax[1] * fwd[1] + ax[2] * fwd[2]).abs() < 0.5 {
                edge += 1;
            }
            let (mut vis, mut n, mut front) = (0.0, 0, None);
            for &p in &part {
                if let Some((v, fr2)) = g.inst(p).and_then(|i| seen(g, &cam, i)) {
                    vis += v;
                    n += 1;
                    front = front.or(fr2);
                }
            }
            if n > 0 && vis / (n as f64) < 0.4 {
                hidden.push((*f, front.map(|i| g.insts[i].name.clone())));
            }
        }
        let many = st.len().div_ceil(2);
        if hidden.len() < many && edge < many {
            continue;
        }
        let why = if hidden.len() >= many {
            let fs: Vec<String> = hidden.iter().map(|h| format!("f{}", h.0)).collect();
            let by = hidden.iter().find_map(|h| h.1.clone());
            format!(
                "the stills {} see under 40% of it{}",
                fs.join(","),
                by.map(|b| format!(" ({b} in front)")).unwrap_or_default()
            )
        } else {
            "the stills see the swing edge-on (it moves toward and away from the camera)".into()
        };
        let mut line = format!("\n! {pname} swings {}° but {why}", num(swing, 0));
        // turn the root about world z so the swing axis runs along the stills' views
        let flat = axes.iter().all(|a| a[0] * a[0] + a[1] * a[1] >= 0.25);
        if flat && !views.is_empty() {
            let score = |deg: f64| {
                let (c, s2) = (deg.to_radians().cos(), deg.to_radians().sin());
                axes.iter()
                    .zip(&views)
                    .map(|(a, v)| {
                        let r = [a[0] * c - a[1] * s2, a[0] * s2 + a[1] * c];
                        let rl = (r[0] * r[0] + r[1] * r[1]).sqrt().max(1e-9);
                        let vl = (v[0] * v[0] + v[1] * v[1]).sqrt().max(1e-9);
                        ((r[0] * v[0] + r[1] * v[1]) / (rl * vl)).abs()
                    })
                    .fold(f64::MAX, f64::min)
            };
            // the smallest turn within 0.02 of the best score
            let m = (-179..=180).map(|d| score(d as f64)).fold(0.0, f64::max);
            let best = (0..=180i32)
                .flat_map(|d| [-d, d])
                .find(|d| score(*d as f64) >= m - 0.02)
                .map(|d| (0.0, d))
                .unwrap_or((0.0, 0));
            let turn = best.1 - best.1 % 5;
            if turn != 0 && score(turn as f64) >= score(0.0) + 0.2 {
                let r = name(root);
                line += &format!(
                    "; turning {r} {turn}° shows it side-on{}",
                    fix(&format!("obj {r} rot+=0,0,{turn}"))
                );
            }
        }
        t += &line;
    }
    t
}

/// Per body mesh, per sampled frame: the share of the part's vertices inside its world bounds
/// (shrunk 10% toward the centre).
fn inside(geos: &[Geo], part: &[Id], body: &[Id]) -> HashMap<Id, Vec<f64>> {
    let mut out: HashMap<Id, Vec<f64>> = HashMap::new();
    for g in geos {
        let vs: Vec<[f32; 3]> = part
            .iter()
            .filter_map(|p| g.inst(*p))
            .flat_map(|i| g.insts[i].world_verts((g.insts[i].mesh.verts.len() / 200).max(1)))
            .collect();
        for &b in body {
            let Some(j) = g.inst(b) else { continue };
            let bb = &g.insts[j].bb;
            let lo: [f32; 3] = std::array::from_fn(|k| bb.min[k] + 0.1 * (bb.max[k] - bb.min[k]));
            let hi: [f32; 3] = std::array::from_fn(|k| bb.max[k] - 0.1 * (bb.max[k] - bb.min[k]));
            let n = vs
                .iter()
                .filter(|v| (0..3).all(|k| v[k] >= lo[k] && v[k] <= hi[k]))
                .count();
            out.entry(b)
                .or_default()
                .push(n as f64 / vs.len().max(1) as f64);
        }
    }
    out
}

/// Whether `amp <pname> x=-1` takes the part out of `j`: on a copy of the scene, the most of it
/// inside `j` falls to half of `hi` or less.
#[allow(clippy::too_many_arguments)]
fn mirror_clears(
    s: &Scene,
    anim: &Anim,
    cache: &mut MeshCache,
    dir: &Path,
    pname: &str,
    part: &[Id],
    body: &[Id],
    j: Id,
    fr: &[i32],
    hi: f64,
) -> bool {
    let mut m = s.clone();
    let a = crate::keys::AmpLine {
        sel: pname.to_string(),
        x: -1.0,
        pos: false,
    };
    if crate::keys::amp(&mut m, anim, &a).is_err() {
        return false;
    }
    let an = Anim::load(&m, &mut kiln_io::glb::Assets::new(dir));
    let geos: Vec<Geo> = fr.iter().map(|f| Geo::build(&m, &an, cache, *f)).collect();
    let after = inside(&geos, part, body)
        .get(&j)
        .map_or(0.0, |v| v.iter().copied().fold(0.0, f64::max));
    after <= hi / 2.0
}

#[cfg(test)]
mod tests {
    use crate::{keys, text::tokens};

    /// The K8 toon start in prims: a wave from straight up in across the head, on a figure the
    /// camera sees side-on. The line names the head and gives the mirror; mirrored, it is gone.
    #[test]
    fn wave_into_head_is_mirrored_out() {
        let mut s = kiln_lang::parse(
            "kiln 1\nscene s\ntimeline fps=30 frames=0..59\nmesh body cylinder r=0.28 depth=0.8\nmesh head sphere r=0.26\nmesh arm cylinder r=0.07 depth=0.55\nobj Figure rot=0,0,-20\nobj Body mesh=body parent=Figure pos=0,0,0.75\nobj Head mesh=head parent=Figure pos=0,0,1.62\nobj Pivot parent=Figure pos=0,0.33,1.2 rot=-175,0,0\nobj Arm mesh=arm parent=Pivot pos=0,0,-0.27\ncam C lens=35 pos=0,-7,1.6 rot=90,0,0\n",
        )
        .unwrap();
        let a0 = kiln_oracle::Anim::default();
        for f in (0..60).step_by(10) {
            let r = if (f / 10) % 2 == 1 { -125 } else { -175 };
            let l = format!("key Pivot frame={f} rot={r},0,0");
            keys::apply(&mut s, &a0, &keys::parse(&tokens(&l)[1..]).unwrap()).unwrap();
        }
        let dir = std::path::Path::new(".");
        let mut c = kiln_oracle::MeshCache::new(dir);
        let a = kiln_oracle::Anim::load(&s, &mut kiln_io::glb::Assets::new(dir));
        let t = super::hidden_lines(&s, &a, &mut c, dir, &[]);
        assert!(t.contains("! Pivot swings 50° into Head ("), "{t}");
        assert!(t.contains("⟨fix amp Pivot x=-1⟩"), "{t}");
        keys::amp(
            &mut s,
            &a,
            &keys::parse_amp(&tokens("amp Pivot x=-1")[1..]).unwrap(),
        )
        .unwrap();
        let a = kiln_oracle::Anim::load(&s, &mut kiln_io::glb::Assets::new(dir));
        let t = super::hidden_lines(&s, &a, &mut c, dir, &[]);
        assert!(!t.contains("into Head"), "{t}");
    }
}

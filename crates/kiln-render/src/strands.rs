//! Strands (`strands <obj> ...`, k87): grown on the mesh at rest by [`kiln_ir::strands`], drawn as ribbons that the GPU
//! keeps turned towards the camera and the main light and on the surface they grow from.

use jolteon_gpu::StrandView;
use jolteon_ir::{Aabb, Camera, CameraProjection, KilnRibbons, KilnStrands, LightKind, Mesh, Scene, SceneObject, Vec3};
use kiln_io::mask::Mask;
use kiln_ir::strands::{at_rest, grow_posed, Skin, Strands};
use rayon::prelude::*;
use std::sync::Arc;

use crate::source::SceneSnapshot;

/// How much surface part `part` of a body has for the strands `s`: of the body at rest, so a pose moves none to another.
pub(crate) fn area(snap: &SceneSnapshot, body: usize, part: usize, s: &Strands) -> f64 {
    let m = &snap.scene.meshes[snap.scene.objects[body].mesh_idx];
    let posed: Vec<_> = m.positions.iter().map(|p| [p.x, -p.z, p.y]).collect();
    let skin = Skin { positions: &posed, normals: &[], uvs: &[], tris: &m.indices };
    at_rest(s, part, &skin).map_or_else(|| f64::from(m.surface_area()), |r| r.area())
}

/// Grow `s` on scene object `body`, part `part` of the furred object, and add the strands to the snapshot as an object of their own.
pub(crate) fn add(snap: &mut SceneSnapshot, body: usize, part: usize, s: &Strands, material: Option<u32>, map: Option<&Mask>, name: &str) {
    let scene = &mut snap.scene;
    let o = scene.objects[body].clone();
    if !o.visible {
        return; // hidden when the shot loads: not on the GPU; showing it later loads the shot again
    }
    let m = &scene.meshes[o.mesh_idx];
    // Meshes keep glTF's axes in their own space (y up); strands grow in Kiln's (z up).
    let v3 = |v: &[Vec3]| v.iter().map(|p| [p.x, -p.z, p.y]).collect::<Vec<_>>();
    let (pos, nrm) = (v3(&m.positions), v3(&m.normals));
    let uvs: Vec<[f32; 2]> = m.uvs.iter().map(|u| [u.x, u.y]).collect();
    // The columns are the mesh's axes: x, up, towards the viewer.
    let len = |c: usize| o.transform.cols[c][..3].iter().map(|v| v * v).sum::<f32>().sqrt();
    let skin = Skin { positions: &pos, normals: &nrm, uvs: &uvs, tris: &m.indices };
    if !s.rest.is_empty() && at_rest(s, part, &skin).is_none() {
        snap.warnings.push(format!("strands on {name}: the posed mesh does not match the one at rest, so they move over the skin"));
    }
    let g = grow_posed(s, part, &skin, [len(0), len(2), len(1)], &|uv| map.map_or(1.0, |m| m.at(uv)));
    if g.roots.is_empty() {
        snap.warnings.push(format!("strands on {name}: no strand grows (check map=, near= and ground=)"));
        return;
    }
    let material = material.or(o.material_override).or_else(|| m.tri_materials.first().copied()).unwrap_or(0);
    let w = g.segs + 1;
    let mut points: Vec<[f32; 4]> = g.points.par_iter().map(|p| [p[0], p[2], -p[1], 0.0]).collect();
    let roots: Vec<[u32; 4]> = g
        .roots
        .par_iter().zip(points.par_chunks_exact_mut(w)).map(|(r, c)| {
        c[0][3] = r.width;
        c[1][3] = r.shade;
        let t = m.indices[r.tri as usize];
        let q = |x: f32| (x.clamp(0.0, 1.0) * 65535.0).round() as u32;
        [t[0], t[1], t[2], q(r.bary[0]) | q(r.bary[1]) << 16]
    })
    .collect();
    let none = || Aabb::new(Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    let bounds = points.par_iter().fold(none, |b, p| {
        let p = Vec3::new(p[0], p[1], p[2]);
        Aabb::new(b.min.min(p), b.max.max(p))
    });
    let bounds = bounds.reduce(none, |a, b| Aabb::new(a.min.min(b.min), a.max.max(b.max)));
    let points = Arc::new(points);
    let k = KilnStrands {
        object: scene.objects.len(),
        body,
        follow: snap.deform.meshes.iter().any(|d| d.object == body),
        blade: s.blade,
        segs: g.segs as u32,
        ramp: [s.root, s.tip],
        points: points.clone(),
        roots: roots.into(),
    };
    let uvs = g.roots.iter().map(|r| jolteon_ir::Vec2::new(r.uv[0], r.uv[1])).collect();
    let ribbons = Some(KilnRibbons::new(k.segs, points, uvs));
    scene.meshes.push(Mesh { name: format!("{name}.strands"), tri_materials: vec![material], bounds, kiln_ribbons: ribbons, ..Mesh::default() }.into());
    let id = scene.objects.iter().map(|o| o.id).max().unwrap_or(0) + 1;
    let mut so = SceneObject::new(id, format!("{name}.strands"), scene.meshes.len() - 1);
    so.material_override = Some(material);
    (so.transform, so.inv_transform) = (o.transform, o.inv_transform);
    (so.visible, so.visible_camera, so.casts_shadow) = (o.visible, o.visible_camera, o.casts_shadow);
    so.light_sets = o.light_sets;
    (so.is_shadow_catcher, so.kiln_holdout) = (o.is_shadow_catcher, o.kiln_holdout);
    scene.objects.push(so);
    scene.kiln_strands.push(k);
    // Both keep a place of their own in the ray tracing scene.
    snap.dynamic[body] = true;
    snap.dynamic.push(true);
}

/// The strands are on the GPU: nothing of `scene` needs their points any more.
pub(crate) fn forget(scene: &mut Scene) {
    for k in &mut scene.kiln_strands {
        (k.points, k.roots) = Default::default();
        let m = &mut scene.meshes[scene.objects[k.object].mesh_idx];
        *m = m.without_ribbons().into();
    }
}

/// What the ribbons turn to in a `width` x `height` picture; `None` without strands.
pub(crate) fn view(scene: &Scene, width: u32, height: u32, min_px: f32) -> Option<StrandView> {
    let body = scene.kiln_strands.first()?.body;
    let cam: &Camera = &scene.camera;
    let (cam4, ortho_px) = match cam.projection {
        CameraProjection::Orthographic { ortho_scale } => {
            let d = (cam.pos - cam.target).normalize();
            ([d.x, d.y, d.z, 0.0], ortho_scale / width.max(height).max(1) as f32)
        }
        // Panoramas and ray tables see about half a turn from top to bottom.
        CameraProjection::Lens(_) | CameraProjection::Rays { .. } => {
            ([cam.pos.x, cam.pos.y, cam.pos.z, std::f32::consts::PI / height.max(1) as f32], 0.0)
        }
        CameraProjection::Perspective => {
            let px = 2.0 * (cam.fov_y_deg.to_radians() * 0.5).tan() / height.max(1) as f32;
            ([cam.pos.x, cam.pos.y, cam.pos.z, px], 0.0)
        }
    };
    // The light that gives most at the middle of the first body with strands.
    let o = &scene.objects[body];
    let b = scene.meshes[o.mesh_idx].bounds;
    let at = o.transform.transform_point((b.min + b.max) * 0.5);
    let mut best = (0.0f32, [0.0f32; 4]);
    for l in &scene.lights {
        let to = l.pos - at;
        let d2 = to.len_sq().max(1e-4);
        let lum = l.color.luminance() * l.power;
        let (e, v) = match l.kind {
            LightKind::Sun { .. } => (lum, [-l.dir.x, -l.dir.y, -l.dir.z, 2.0]),
            LightKind::Point { .. } | LightKind::Spot { .. } => (lum / (40.0 * d2), [l.pos.x, l.pos.y, l.pos.z, 1.0]),
            _ => (lum * (-l.dir.dot(to.normalize())).max(0.0) / (10.0 * d2), [l.pos.x, l.pos.y, l.pos.z, 1.0]),
        };
        if e > best.0 {
            best = (e, v);
        }
    }
    Some(StrandView { cam: cam4, ortho_px, light: best.1, min_px, turned: false })
}

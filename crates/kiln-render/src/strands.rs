//! Strands (`strands <obj> ...`, k87): grown on the mesh at rest by [`kiln_ir::strands`], drawn as ribbons that the GPU
//! keeps turned towards the camera and the main light and on the surface they grow from.

use jolteon_gpu::StrandView;
use jolteon_ir::{
    Aabb, Camera, CameraProjection, KilnRibbons, KilnStrands, LightKind, Mesh, Scene, SceneObject,
    Vec3, LOBE_ALPHA_BLEND,
};
use kiln_io::mask::Mask;
use kiln_ir::strands::{at_rest, grow_posed, Skin, Strands};
use rayon::prelude::*;
use std::sync::Arc;

use crate::source::{FrameDeltas, SceneSnapshot};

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

/// Bodies with fewer strands are left as they are. (One in [`THIN`] of these is still a coat that `fast` draws as the whole one.)
const FEW: usize = 20_000;
/// Of the strands that no picture shows one in so many stays, and is so many times as wide: it keeps about the same light
/// off, and what shines shows no bald body.
const THIN: u32 = 8;
/// So much more than the picture counts as seen, of half its size, and round every root so many times its strand's length.
const EDGE: f32 = 0.1;
const ROUND: f32 = 4.0;

/// What a picture shows.
struct Eye {
    cam: Camera,
    basis: (Vec3, Vec3, Vec3),
    /// Half the picture across and up, and its middle: at one metre, or in metres (`ortho`).
    half: [f32; 2],
    mid: [f32; 2],
    ortho: bool,
}

impl Eye {
    /// `None`: a panorama or a lens of its own, which can see anything.
    fn new(cam: &Camera, [w, h]: [u32; 2]) -> Option<Eye> {
        let (ortho, up) = match cam.projection {
            CameraProjection::Perspective => (false, (cam.fov_y_deg.to_radians() * 0.5).tan()),
            CameraProjection::Orthographic { ortho_scale } => {
                (true, ortho_scale * 0.5 * h as f32 / w.max(1) as f32)
            }
            _ => return None,
        };
        let half = [up * w as f32 / h.max(1) as f32, up];
        Some(Eye {
            cam: *cam,
            basis: cam.basis(),
            half,
            mid: [2.0 * cam.shift_x * half[0], 2.0 * cam.shift_y * half[1]],
            ortho,
        })
    }

    /// Whether some of a ball is in the picture, or nearly.
    fn sees(&self, at: Vec3, r: f32) -> bool {
        let d = at - self.cam.pos;
        let (c, z) = (
            [d.dot(self.basis.0), d.dot(self.basis.1)],
            d.dot(self.basis.2),
        );
        // out of focus it is as much larger
        let f = self.cam.focus_distance.max(1e-3);
        let r = r + self.cam.aperture_radius() * (z - f).abs() / f;
        z > -r
            && (0..2).all(|k| {
                let (half, mid) = (self.half[k] * (1.0 + EDGE), self.mid[k]);
                if self.ortho {
                    (c[k] - mid).abs() <= half + r
                } else {
                    (c[k] - mid * z).abs() <= half * z + r * (half + mid.abs()).hypot(1.0)
                }
            })
    }
}

/// Which strands the pictures of a render show ([`Seen::look`] for each of them, [`Seen::thin`] at the end).
pub(crate) struct Seen {
    /// For each strand of each entry of `kiln_strands`: is it seen, and how far it reaches from its root.
    of: Vec<(Vec<bool>, Vec<f32>)>,
}

impl Seen {
    pub(crate) fn new(scene: &Scene) -> Option<Seen> {
        let far = |c: &[[f32; 4]]| {
            c.iter()
                .map(|p| (0..3).map(|k| (p[k] - c[0][k]).powi(2)).sum::<f32>())
                .fold(0.0, f32::max)
                .sqrt()
        };
        let of: Vec<_> = scene
            .kiln_strands
            .iter()
            .map(|k| {
                if k.roots.len() < FEW || k.segs < 2 {
                    (vec![], vec![])
                } else {
                    (
                        vec![false; k.roots.len()],
                        k.points
                            .par_chunks_exact(k.segs as usize + 1)
                            .map(far)
                            .collect(),
                    )
                }
            })
            .collect();
        of.iter().any(|x| !x.0.is_empty()).then_some(Seen { of })
    }

    /// One moment of a picture of so many pixels. False: any strand can be in it.
    pub(crate) fn look(&mut self, snap: &SceneSnapshot, d: &FrameDeltas, size: [u32; 2]) -> bool {
        let scene = &snap.scene;
        let Some(eye) = Eye::new(&d.camera.unwrap_or(scene.camera), size) else {
            return false;
        };
        let place = |i: usize| {
            d.transforms
                .iter()
                .find(|t| t.0 as usize == i)
                .map_or(scene.objects[i].transform, |t| t.1)
        };
        let shown = |i: usize| {
            d.visibility
                .iter()
                .find(|v| v.0 as usize == i)
                .map_or(scene.objects[i].visible, |v| v.1)
        };
        let wide = |m: &jolteon_ir::Mat4| {
            (0..3)
                .map(|c| m.cols[c][..3].iter().map(|v| v * v).sum::<f32>().sqrt())
                .fold(0.0, f32::max)
        };
        // the shine of a clear lens (alpha under a tenth) is too faint to show single hairs
        let clear = |m: &jolteon_ir::Material| {
            m.pbr.flags & LOBE_ALPHA_BLEND != 0 && m.pbr.opacity < 0.1 && m.kiln_graph.is_none()
        };
        let mirror = |i: u32| {
            scene.materials.get(i as usize).is_some_and(|m| {
                m.pbr.base_metalness >= 0.5 && m.pbr.specular_roughness <= 0.1 && !clear(m)
            })
        };
        // a mirror that takes up a tenth of the picture's height or more
        for (i, o) in scene.objects.iter().enumerate() {
            let Some(m) = scene.meshes.get(o.mesh_idx).filter(|_| shown(i)) else {
                continue;
            };
            if o.material_override
                .map_or_else(|| m.tri_materials.iter().any(|t| mirror(*t)), mirror)
            {
                let t = place(i);
                let (at, r) = (
                    t.transform_point((m.bounds.min + m.bounds.max) * 0.5),
                    (m.bounds.max - m.bounds.min).len() * 0.5 * wide(&t),
                );
                let z = if eye.ortho {
                    1.0
                } else {
                    (at - eye.cam.pos).dot(eye.basis.2).max(0.0)
                };
                if eye.sees(at, r) && r >= 0.1 * eye.half[1] * z {
                    if kiln_io::times::on() {
                        eprintln!("HAIR all kept, {} is a mirror", o.name);
                    }
                    return false;
                }
            }
        }
        for (k, (seen, reach)) in scene.kiln_strands.iter().zip(&mut self.of) {
            if seen.is_empty() || !shown(k.body) {
                continue;
            }
            let rest = &scene.meshes[scene.objects[k.body].mesh_idx].positions;
            let (t, bent) = (
                place(k.body),
                snap.deform.meshes.iter().find(|m| m.object == k.body),
            );
            let posed: Vec<Vec3> = match bent {
                Some(m) => (0..rest.len())
                    .into_par_iter()
                    .map(|v| {
                        t.transform_point(crate::motion::deformed(
                            &snap.deform,
                            m,
                            rest.len(),
                            v,
                            d,
                        ))
                    })
                    .collect(),
                None => rest.par_iter().map(|p| t.transform_point(*p)).collect(),
            };
            let s = wide(&t) * ROUND;
            let part = |x: u32| x as f32 / 65535.0;
            seen.par_iter_mut()
                .zip(reach.par_iter())
                .zip(k.roots.par_iter())
                .filter(|x| !*x.0 .0)
                .for_each(|((seen, reach), r)| {
                    let p = |i: usize| posed[r[i] as usize];
                    let at = p(0)
                        + (p(1) - p(0)) * part(r[3] & 0xffff)
                        + (p(2) - p(0)) * part(r[3] >> 16);
                    *seen = eye.sees(at, reach * s);
                });
        }
        true
    }

    /// Thin out what was not seen. The strands that stay keep their numbers, so they look the same whichever others go.
    pub(crate) fn thin(self, scene: &mut Scene) {
        let (mut all, mut gone) = (0, 0);
        for (k, (seen, _)) in scene.kiln_strands.iter_mut().zip(self.of) {
            let stays =
                |i: &u32| seen[*i as usize] || i.wrapping_mul(0x27D4_EB2F) >> 16 < 0x1_0000 / THIN;
            let keep: Vec<u32> = (0..seen.len() as u32)
                .into_par_iter()
                .filter(stays)
                .collect();
            all += k.roots.len();
            if seen.is_empty() || keep.len() * 10 > seen.len() * 9 {
                continue; // not looked at, or not worth it
            }
            gone += seen.len() - keep.len();
            let w = k.segs as usize + 1;
            let mut points = vec![[0.0f32; 4]; keep.len() * w];
            points
                .par_chunks_exact_mut(w)
                .zip(keep.par_iter())
                .for_each(|(to, i)| {
                    let i = *i as usize;
                    to.copy_from_slice(&k.points[i * w..(i + 1) * w]);
                    if !seen[i] {
                        to[0][3] *= THIN as f32;
                    }
                    to[w - 1][3] = i as f32 + 1.0;
                });
            let points = Arc::new(points);
            k.roots = keep
                .par_iter()
                .map(|i| k.roots[*i as usize])
                .collect::<Vec<_>>()
                .into();
            k.points = points.clone();
            let m = &mut scene.meshes[scene.objects[k.object].mesh_idx];
            let ribbons = m.kiln_ribbons.as_ref().map(|r| r.pick(&keep, points));
            *m = Mesh {
                kiln_ribbons: ribbons,
                ..m.without_ribbons()
            }
            .into();
        }
        if kiln_io::times::on() {
            eprintln!("HAIR {gone} of {all} strands are in no picture and left out");
        }
    }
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

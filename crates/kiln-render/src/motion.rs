//! Motion blur: how far things move on screen while the shutter is open, and how many poses that needs.
//!
//! A blurred frame poses the resident scene at evenly spaced times across the shutter (`render shutter=`, frames,
//! centred on the frame as Blender's) and shares the frame's samples among the poses (jolteon k80), so there is one
//! denoise and one encode per frame. `pt` takes the pose count from the motion measured here; `fast` gives every
//! accumulated sample its own pose.

use crate::source::{DeformSpec, FrameDeltas};
use jolteon_ir::{Camera, CameraProjection, Mat4, Scene, Vec3};

/// Vertices sampled per deforming mesh to tell whether it moved, and to measure how far.
const VERTS_PER_MESH: usize = 256;
const VERTS_MEASURED: usize = 1024;
/// Below this many px of the rendered image nothing is smeared.
const SHARP_PX: f32 = 0.5;
/// Poses `pt` takes for what cannot be measured. Up to so many it takes one for every px of motion, then one for two.
pub(crate) const USUAL_POSES: u32 = 16;
const MAX_POSES: u32 = 64;

/// Poses for `px` pixels of motion within the shutter.
///
/// ```
/// use kiln_render::motion::poses_for;
/// assert_eq!([0.0, 0.4, 0.5, 3.0, 3.1, 15.5].map(poses_for), [1, 1, 2, 3, 4, 16]);
/// assert_eq!(poses_for(30.0), 16);
/// assert_eq!(poses_for(60.0), 32); // 30 steps of 2 px, rounded up to a power of two
/// assert_eq!(poses_for(4000.0), 64);
/// ```
pub fn poses_for(px: f32) -> u32 {
    if px < SHARP_PX {
        return 1;
    }
    if px <= USUAL_POSES as f32 {
        return (px.ceil() as u32).max(2);
    }
    ((px / 2.0).ceil().min(MAX_POSES as f32) as u32)
        .next_power_of_two()
        .clamp(USUAL_POSES, MAX_POSES)
}

/// `KILN_SHARP_PX=<px>`: nothing needs to move less than this between two poses, so a short blur of `px` gets fewer of its `n` poses, but
/// 8 or more. For pictures of few samples, where every pose costs an update of the fur. A long blur keeps all.
pub(crate) fn fewer_poses(n: u32, px: f32) -> u32 {
    let step = std::env::var("KILN_SHARP_PX").ok().and_then(|v| v.parse::<f32>().ok()).filter(|s| *s > 0.0);
    step.map_or(n, |s| n.min((px / s).ceil().max(8.0) as u32))
}

/// Moments that share `spp` samples when `n` are wanted. `fewer`: of the two counts that fit the samples the smaller one, when
/// it is three quarters of the wish and 16 or more. Every moment costs an update of all ray trees.
pub(crate) fn moments(spp: u32, n: u32, fewer: bool) -> u32 {
    let all = jolteon_gpu::kiln_motion_split(spp, n).0;
    if fewer && all != n && 2 * all >= 3 * n && all >= 32 { all / 2 } else { all }
}

/// Times (seconds) of `n` poses: the middles of `n` equal parts of the shutter interval around `centre`.
///
/// ```
/// assert_eq!(kiln_render::motion::pose_times(2.0, 1.0, 4), vec![1.625, 1.875, 2.125, 2.375]);
/// ```
pub fn pose_times(centre: f64, shutter_s: f64, n: u32) -> Vec<f64> {
    let n = n.max(1);
    (0..n)
        .map(|i| centre + shutter_s * ((i as f64 + 0.5) / n as f64 - 0.5))
        .collect()
}

/// Pixel position of `p`, `None` behind the camera.
fn project(cam: &Camera, basis: &(Vec3, Vec3, Vec3), w: f32, h: f32, p: Vec3) -> Option<[f32; 2]> {
    let (r, u, f) = *basis;
    let d = p - cam.pos;
    let z = d.dot(f);
    let (sx, sy) = match cam.projection {
        CameraProjection::Lens(ref l) => {
            let q = crate::lens::point(l, Vec3::new(d.dot(r), d.dot(u), z))?;
            (2.0 * q[0] - 1.0, 2.0 * q[1] - 1.0)
        }
        CameraProjection::Perspective | CameraProjection::Rays { .. } => {
            if z <= cam.z_near.max(1e-3) {
                return None;
            }
            let hh = (cam.fov_y_deg.to_radians() * 0.5).tan() * z;
            (d.dot(r) / (hh * w / h), d.dot(u) / hh)
        }
        CameraProjection::Orthographic { ortho_scale } => {
            let hw = ortho_scale * 0.5;
            (d.dot(r) / hw, d.dot(u) / (hw * h / w))
        }
    };
    Some([
        (sx - 2.0 * cam.shift_x + 1.0) * 0.5 * w,
        (1.0 - sy + 2.0 * cam.shift_y) * 0.5 * h,
    ])
}

/// Position of rest vertex `v` of deforming mesh `m` in object space at state `d`.
pub(crate) fn deformed(
    spec: &DeformSpec,
    m: &jolteon_gpu::DeformMesh,
    count: usize,
    v: usize,
    d: &FrameDeltas,
) -> Vec3 {
    let r = m.rest_offset as usize + v;
    let at = |a: &[f32; 4]| Vec3::new(a[0], a[1], a[2]);
    let mut p = spec.rest.get(r * 3).map(at).unwrap_or_default();
    for t in 0..m.morph_targets as usize {
        let w = d.morph_weights.get(m.morph_weight_base as usize + t).copied().unwrap_or(0.0);
        if w != 0.0 {
            if let Some(x) = spec.morph_deltas.get((m.morph_delta_base as usize + t * count + v) * 3) {
                p += at(x) * w;
            }
        }
    }
    if !m.skinned {
        return p;
    }
    let mut q = [0.0f32; 3];
    for k in 0..2 {
        let (Some(j), Some(w)) = (spec.joints.get(r * 2 + k), spec.weights.get(r * 2 + k)) else {
            continue;
        };
        for c in 0..4 {
            if w[c] != 0.0 {
                let b = (m.joint_base + j[c]) as usize * 3;
                for (i, q) in q.iter_mut().enumerate() {
                    if let Some(row) = d.joint_rows.get(b + i) {
                        *q += w[c] * (row[0] * p.x + row[1] * p.y + row[2] * p.z + row[3]);
                    }
                }
            }
        }
    }
    Vec3::from_array(q)
}

/// Largest screen motion (px of a `w` x `h` image) between the states at the start, middle and end of the shutter:
/// object bounds, sampled vertices of deforming meshes, the `paths` of particles and the camera. 0 when nothing moves. `cam`: the camera of
/// a state without one. First what is in the picture at one of the three times, then what never is, as long as its way looks from the camera:
/// its shadow can cross the picture.
#[allow(clippy::too_many_arguments)]
pub fn screen_motion(
    scene: &Scene,
    spec: &DeformSpec,
    cam: &Camera,
    fixed_camera: bool,
    states: [&FrameDeltas; 3],
    paths: &[[Vec3; 3]],
    w: u32,
    h: u32,
) -> [f32; 2] {
    use rayon::prelude::*;
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let cams = states.map(|d| if fixed_camera { *cam } else { d.camera.unwrap_or(*cam) });
    let basis = cams.map(|c| c.basis());
    let long = match cams[1].projection {
        CameraProjection::Orthographic { ortho_scale } => w / ortho_scale.max(1e-6),
        CameraProjection::Perspective => {
            0.5 * h / (cams[1].fov_y_deg.to_radians() * 0.5).tan().max(1e-3)
        }
        _ => h / std::f32::consts::PI,
    };
    let far = |p: Vec3| {
        if matches!(cams[1].projection, CameraProjection::Orthographic { .. }) {
            1.0
        } else {
            (p - cams[1].pos).len().max(0.01)
        }
    };
    // px in the picture, px beside it, the nearest point
    let none = [0.0, 0.0, f32::INFINITY];
    let most = |a: [f32; 3], b: [f32; 3]| [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2])];
    let way = |p: [Vec3; 3]| -> [f32; 3] {
        let near = (p[1] - cams[1].pos).len();
        let s: [Option<[f32; 2]>; 3] = std::array::from_fn(|i| project(&cams[i], &basis[i], w, h, p[i]));
        let inside = |q: &[f32; 2]| q[0] > -0.1 * w && q[0] < 1.1 * w && q[1] > -0.1 * h && q[1] < 1.1 * h;
        if !s.iter().flatten().any(inside) {
            return [
                0.0,
                ((p[1] - p[0]).len() + (p[2] - p[1]).len()) * long / far(p[1]),
                near,
            ];
        }
        let pano = matches!(cams[1].projection, CameraProjection::Lens(_));
        let dist = |a: Option<[f32; 2]>, b: Option<[f32; 2]>| match (a, b) {
            _ if pano && (a.is_none() || b.is_none()) => 0.0,
            // over the seam of a panorama
            (Some(a), Some(b)) if pano && (a[0] - b[0]).abs() > 0.5 * w => 0.0,
            (Some(a), Some(b)) => ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt(),
            _ => w.max(h), // crosses the camera plane
        };
        // Through the middle, so a full turn within the shutter is not read as standing still.
        [dist(s[0], s[1]) + dist(s[1], s[2]), 0.0, near]
    };
    let at = |d: &FrameDeltas, oi: usize, rest: &Mat4| {
        d.transforms.iter().find(|(o, _)| *o as usize == oi).map_or(*rest, |(_, m)| *m)
    };
    // `find` per object is quadratic: index the moving ones once.
    let moving: std::collections::HashMap<usize, [Mat4; 3]> = states[1]
        .transforms
        .iter()
        .map(|(o, m)| {
            let (o, m) = (*o as usize, *m);
            (o, [at(states[0], o, &m), m, at(states[2], o, &m)])
        })
        .collect();
    let deforming: std::collections::HashSet<usize> = spec.meshes.iter().map(|m| m.object).collect();
    let stiff = |(oi, o): (usize, &jolteon_ir::SceneObject)| {
        let mut worst = none;
        let Some(mesh) = scene
            .meshes
            .get(o.mesh_idx)
            .filter(|_| o.visible && !deforming.contains(&oi))
        else {
            return worst;
        };
        let ms = moving.get(&oi).copied().unwrap_or([o.transform; 3]);
        let (lo, hi) = (mesh.bounds.min, mesh.bounds.max);
        for k in 0..8 {
            let c = Vec3::new(
                if k & 1 == 0 { lo.x } else { hi.x },
                if k & 2 == 0 { lo.y } else { hi.y },
                if k & 4 == 0 { lo.z } else { hi.z },
            );
            worst = most(worst, way([0, 1, 2].map(|i| ms[i].transform_point(c))));
        }
        worst
    };
    let bent = |m: &jolteon_gpu::DeformMesh| {
        let (Some(o), Some(mesh)) = (
            scene.objects.get(m.object),
            scene.objects.get(m.object).and_then(|o| scene.meshes.get(o.mesh_idx)),
        ) else {
            return none;
        };
        if !o.visible {
            return none;
        }
        let count = mesh.positions.len();
        let ms = moving.get(&m.object).copied().unwrap_or([o.transform; 3]);
        (0..count)
            .step_by((count / VERTS_MEASURED).max(1))
            .map(|v| {
                way(std::array::from_fn(|i| {
                    ms[i].transform_point(deformed(spec, m, count, v, states[i]))
                }))
            })
            .fold(none, most)
    };
    let [mut seen, mut beside, near] = most(
        scene
            .objects
            .par_iter()
            .enumerate()
            .map(stiff)
            .reduce(|| none, most),
        spec.meshes.par_iter().map(bent).reduce(|| none, most),
    );
    let mut add = |p: [Vec3; 3]| {
        let [a, b, _] = way(p);
        (seen, beside) = (seen.max(a), beside.max(b));
    };
    paths.iter().for_each(|p| add(*p));
    // What a moving camera sees between object corners (a floor, walls): a 3 x 3 grid of points at the distance of
    // the nearest corner, 1..20 m.
    if !same_camera(&cams[0], &cams[1]) || !same_camera(&cams[1], &cams[2]) {
        let z = near.clamp(1.0, 20.0);
        let (r, u, f) = basis[1];
        let hh = (cams[1].fov_y_deg.to_radians() * 0.5).tan();
        for k in 0..9 {
            let (x, y) = ((k % 3) as f32 - 1.0, (k / 3) as f32 - 1.0);
            let dir = f + r * (x * 0.8 * hh * w / h) + u * (y * 0.8 * hh);
            add([cams[1].pos + dir * z; 3]);
        }
    }
    [seen, beside]
}

/// An object as the picture shows it: the box around it, and a number that changes with its place, pose or visibility.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Thing {
    pub state: u64,
    /// Left, top, right, bottom, px; `None` = not in the picture.
    pub rect: Option<[f32; 4]>,
}

/// Boxes around points as the picture shows them, focus blur counted in.
pub(crate) struct Around<'a> {
    cam: &'a Camera,
    basis: (Vec3, Vec3, Vec3),
    size: [f32; 2],
    spread: f32,
}

impl<'a> Around<'a> {
    pub fn new(cam: &'a Camera, w: u32, h: u32) -> Around<'a> {
        let size = [w.max(1) as f32, h.max(1) as f32];
        let spread = cam.aperture_radius() * size[1] / (cam.fov_y_deg.to_radians() * 0.5).tan().max(1e-3) * 0.5;
        Around { cam, basis: cam.basis(), size, spread }
    }

    /// `rect` made large enough for `p`, a place in the world.
    pub fn with(&self, rect: Option<[f32; 4]>, p: Vec3) -> [f32; 4] {
        let [w, h] = self.size;
        // what lies in part behind the camera can be anywhere
        let mut r = [0.0, 0.0, w, h];
        if let Some([x, y]) = project(self.cam, &self.basis, w, h, p) {
            let z = (p - self.cam.pos).dot(self.basis.2).max(self.cam.z_near.max(1e-3));
            let blur = self.spread * (1.0 / z - 1.0 / self.cam.focus_distance.max(1e-3)).abs();
            r = [x - blur, y - blur, x + blur, y + blur];
        }
        rect.map_or(r, |a| [a[0].min(r[0]), a[1].min(r[1]), a[2].max(r[2]), a[3].max(r[3])])
    }
}

/// Every object over the `states` of one shutter (at least one).
pub(crate) fn things(scene: &Scene, spec: &DeformSpec, cam: &Camera, states: &[FrameDeltas], w: u32, h: u32) -> Vec<Thing> {
    use std::hash::{Hash, Hasher};
    let place: Vec<std::collections::HashMap<u32, Mat4>> = states.iter().map(|d| d.transforms.iter().copied().collect()).collect();
    let seen: Vec<std::collections::HashMap<u32, bool>> = states.iter().map(|d| d.visibility.iter().copied().collect()).collect();
    let bent: std::collections::HashMap<usize, &jolteon_gpu::DeformMesh> = spec.meshes.iter().map(|m| (m.object, m)).collect();
    let around = Around::new(cam, w, h);
    let one = |(oi, o): (usize, &jolteon_ir::SceneObject)| {
        let mut key = std::hash::DefaultHasher::new();
        let mut rect: Option<[f32; 4]> = None;
        let mesh = scene.meshes.get(o.mesh_idx);
        let mut add = |p: Vec3| rect = Some(around.with(rect, p));
        for (d, (place, seen)) in states.iter().zip(place.iter().zip(&seen)) {
            let m = place.get(&(oi as u32)).copied().unwrap_or(o.transform);
            let visible = seen.get(&(oi as u32)).copied().unwrap_or(o.visible);
            visible.hash(&mut key);
            let Some(mesh) = mesh.filter(|_| visible) else { continue };
            m.cols.iter().flatten().for_each(|v| v.to_bits().hash(&mut key));
            let count = mesh.positions.len();
            for v in (0..count).step_by((count / VERTS_PER_MESH).max(1)) {
                let p = match bent.get(&oi) {
                    Some(b) => deformed(spec, b, count, v, d),
                    None => mesh.positions[v],
                };
                p.to_array().iter().for_each(|v| v.to_bits().hash(&mut key));
                if bent.contains_key(&oi) {
                    add(m.transform_point(p));
                }
            }
            if !bent.contains_key(&oi) {
                let (lo, hi) = (mesh.bounds.min, mesh.bounds.max);
                for k in 0..8 {
                    let at = |bit: i32, lo: f32, hi: f32| if k & bit == 0 { lo } else { hi };
                    add(m.transform_point(Vec3::new(at(1, lo.x, hi.x), at(2, lo.y, hi.y), at(4, lo.z, hi.z))));
                }
            }
        }
        Thing { state: key.finish(), rect }
    };
    scene.objects.iter().enumerate().map(one).collect()
}

/// Whether anything a renderer sees differs between two states.
pub fn differs(a: &FrameDeltas, b: &FrameDeltas, camera_too: bool) -> bool {
    a.transforms != b.transforms
        || a.joint_rows != b.joint_rows
        || a.morph_weights != b.morph_weights
        || a.lights != b.lights
        || a.materials != b.materials
        || (camera_too
            && match (&a.camera, &b.camera) {
                (Some(a), Some(b)) => !same_camera(a, b),
                (None, None) => false,
                _ => true,
            })
}

pub(crate) fn same_camera(a: &Camera, b: &Camera) -> bool {
    a.pos == b.pos
        && a.target == b.target
        && a.up == b.up
        && a.fov_y_deg == b.fov_y_deg
        && a.projection == b.projection
        && a.focus_distance == b.focus_distance
        && a.f_stop == b.f_stop
        && a.shift_x == b.shift_x
        && a.shift_y == b.shift_y
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam() -> Camera {
        Camera { pos: Vec3::new(0.0, -10.0, 0.0), target: Vec3::ZERO, fov_y_deg: 90.0, ..Camera::default() }
    }

    fn cube_scene() -> Scene {
        let mut s = Scene::default();
        let mut m = jolteon_ir::Mesh {
            positions: vec![Vec3::new(-0.01, -0.01, -0.01), Vec3::new(0.01, 0.01, 0.01), Vec3::ZERO],
            ..Default::default()
        };
        m.bounds.min = m.positions[0];
        m.bounds.max = m.positions[1];
        s.meshes = vec![m.into()];
        s.objects = vec![jolteon_ir::SceneObject::new(0, "o", 0)];
        s
    }

    fn moved(x: f32) -> FrameDeltas {
        let mut m = Mat4::IDENTITY;
        m.cols[3][0] = x;
        FrameDeltas { transforms: vec![(0, m)], ..Default::default() }
    }

    #[test]
    fn a_tuned_film_takes_the_smaller_count_of_moments() {
        let row = |n, fewer| [64, 48, 32, 24, 16, 12, 8].map(|spp| moments(spp, n, fewer));
        // the second row of each is that of `poses` in kiln-tune
        assert_eq!([row(64, false), row(64, true)], [[64, 96, 64, 96, 64, 96, 64], [64, 48, 64, 48, 64, 48, 64]]);
        assert_eq!([row(32, false), row(32, true)], [[32, 32, 32, 48, 32, 48, 32], [32, 32, 32, 24, 32, 24, 32]]);
        // hardly blurred: nothing to save
        assert_eq!([row(16, true), row(13, true)], [row(16, false), row(13, false)]);
    }

    #[test]
    fn an_object_crossing_the_view_is_measured_in_pixels() {
        // 90 degrees vertical at 10 m: 20 m high = 100 px, so 2 m = 10 px
        let s = cube_scene();
        let (a, b, c) = (moved(-1.0), moved(0.0), moved(1.0));
        let [px, _] = screen_motion(
            &s,
            &DeformSpec::default(),
            &cam(),
            true,
            [&a, &b, &c],
            &[],
            100,
            100,
        );
        assert!((px - 10.0).abs() < 0.1, "{px}");
        let still = screen_motion(&s, &DeformSpec::default(), &cam(), true, [&b, &b, &b], &[], 100, 100);
        assert_eq!(still, [0.0; 2]);
    }

    #[test]
    fn motion_outside_the_picture_counts_apart() {
        let s = cube_scene();
        let (a, b, c) = (moved(100.0), moved(110.0), moved(120.0));
        let [px, beside] = screen_motion(
            &s,
            &DeformSpec::default(),
            &cam(),
            true,
            [&a, &b, &c],
            &[],
            100,
            100,
        );
        // 20 m at a distance of 110 m, 50 px for one metre at one metre
        assert!(
            px == 0.0 && (beside - 20.0 / 110.45 * 50.0).abs() < 0.1,
            "{px} {beside}"
        );
    }

    #[test]
    fn a_moving_camera_moves_the_whole_picture() {
        let s = cube_scene();
        let at = |x: f32| {
            let mut c = cam();
            c.pos.x += x;
            c.target.x += x;
            FrameDeltas { camera: Some(c), ..Default::default() }
        };
        let (a, b, c) = (at(-1.0), at(0.0), at(1.0));
        assert!(differs(&a, &b, true) && !differs(&a, &b, false));
        let [px, _] = screen_motion(
            &s,
            &DeformSpec::default(),
            &cam(),
            false,
            [&a, &b, &c],
            &[],
            100,
            100,
        );
        assert!((px - 10.0).abs() < 0.2, "{px}");
    }

    #[test]
    fn a_morphing_mesh_is_measured_at_its_vertices() {
        let s = cube_scene();
        let spec = DeformSpec {
            meshes: vec![jolteon_gpu::DeformMesh { object: 0, morph_targets: 1, ..Default::default() }],
            rest: vec![[0.0; 4]; 9],
            joints: vec![[0; 4]; 6],
            weights: vec![[0.0; 4]; 6],
            morph_deltas: vec![[2.0, 0.0, 0.0, 0.0]; 9],
            joint_count: 0,
            morph_weight_count: 1,
        };
        let d = |w: f32| FrameDeltas {
            morph_weights: vec![w],
            ..Default::default()
        };
        let [px, _] = screen_motion(
            &s,
            &spec,
            &cam(),
            true,
            [&d(0.0), &d(0.5), &d(1.0)],
            &[],
            100,
            100,
        );
        assert!((px - 10.0).abs() < 0.1, "{px}");
    }
}

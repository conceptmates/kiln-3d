//! Gaussian splats (k120): a mesh whose file holds splats is not drawn as a mesh. For every picture (and every pose of a
//! blurred one) the splats are projected to ellipses on the screen, sorted by depth and listed per tile here on the CPU;
//! both engines walk the list of a pixel along the camera ray and stop where the ray meets a mesh. So the splats hide and
//! are hidden by meshes with clean edges. They carry their own light: lamps do not change them and they light nothing.
use jolteon_ir::{Camera, CameraProjection, Mat4, Mesh, Scene, Vec3};
use kiln_io::convert::files::splat::{Splat, Splats};
use rayon::prelude::*;
use std::sync::Arc;

/// The splats an object of the scene stands for.
pub(crate) struct Bound {
    pub object: usize,
    pub data: Arc<Splats>,
    /// Linear colour the splats are multiplied by (`mat base=`).
    pub tint: [f32; 3],
}

/// Side of a tile in pixels; `kiln_splats` in shaders.metal has the same.
const TILE: u32 = 8;
/// How far an ellipse reaches, as the squared distance in standard deviations: 3, as in training.
const REACH: f32 = 9.0;
/// Variance in px that keeps thin splats from slipping through between samples; training adds as much.
const LOW_PASS: f32 = 0.2;
/// What is covered this well needs nothing behind it.
const CLOSED: f32 = 1.0 / 1024.0;

/// Take the boxes that stand for splats out of the ray tracing scene.
pub(crate) fn take(scene: &mut Scene, bound: &[Bound]) {
    if bound.is_empty() {
        return;
    }
    let mut m = Mesh { name: "splats".into(), ..Mesh::default() };
    m.positions = vec![Vec3::ZERO; 3];
    m.normals = vec![Vec3::new(0.0, 0.0, 1.0); 3];
    m.uvs = vec![jolteon_ir::Vec2::new(0.0, 0.0); 3];
    m.indices = vec![[0, 1, 2]];
    m.tri_materials = vec![0];
    m.bounds = jolteon_ir::Aabb::new(Vec3::ZERO, Vec3::ZERO);
    scene.meshes.push(m.into());
    for b in bound {
        scene.objects[b.object].mesh_idx = scene.meshes.len() - 1;
    }
    scene.kiln_splats = true;
}

/// Whether the picture shows splats, and why not if a camera cannot.
pub(crate) fn warning(bound: &[Bound], cam: &Camera) -> Option<String> {
    let flat = matches!(cam.projection, CameraProjection::Perspective | CameraProjection::Orthographic { .. });
    (!bound.is_empty() && !flat).then(|| "Gaussian splats are left out: only perspective and orthographic cameras see them".into())
}

/// The camera, in the terms of `generate_primary_dir` in shaders.metal.
struct View {
    pos: Vec3,
    axes: [Vec3; 3], // right, up, ahead
    /// Pixels per unit of tangent (perspective) or per metre.
    f: f32,
    /// Where the axis ahead meets the picture, px.
    mid: [f32; 2],
    ortho: bool,
    near: f32,
    size: [f32; 2],
    /// Lens radius and distance in focus.
    lens: [f32; 2],
}

impl View {
    fn new(cam: &Camera, width: u32, height: u32) -> Option<View> {
        let (r, u, f) = cam.basis();
        let (w, h) = (width.max(1) as f32, height.max(1) as f32);
        let (ortho, px) = match cam.projection {
            CameraProjection::Perspective => (false, h * 0.5 / (cam.fov_y_deg.to_radians() * 0.5).tan()),
            CameraProjection::Orthographic { ortho_scale } => (true, w / ortho_scale.max(1e-6)),
            _ => return None,
        };
        let mid = [w * (0.5 - cam.shift_x), h * (0.5 + cam.shift_y)];
        let lens = [cam.aperture_radius(), cam.focus_distance.max(1e-3)];
        // a cloud goes through the camera: a splat right before the lens would cover the picture, so without `clip=`
        // clouds start at 10 cm, as in other viewers
        let near = if cam.z_near <= kiln_ir::Camera::FREE { 0.1 } else { cam.z_near };
        Some(View { pos: cam.pos, axes: [r, u, f], f: px, mid, ortho, near, size: [w, h], lens })
    }
}

/// A splat on the screen: `w` are the 12 words the shader reads, `lo` and `hi` its reach in px.
struct Flat {
    z: f32,
    lo: [f32; 2],
    hi: [f32; 2],
    w: [u32; 12],
}

impl Flat {
    fn f(&self, i: usize) -> f32 {
        f32::from_bits(self.w[i])
    }

    /// The least opacity this splat has inside of a tile.
    fn covers(&self, x: u32, y: u32) -> f32 {
        let at = |x: u32, y: u32| {
            let d = [(x * TILE) as f32 - self.f(0), (y * TILE) as f32 - self.f(1)];
            self.f(2) * d[0] * d[0] + 2.0 * self.f(3) * d[0] * d[1] + self.f(4) * d[1] * d[1]
        };
        let q = at(x, y).max(at(x + 1, y)).max(at(x, y + 1)).max(at(x + 1, y + 1));
        if q < REACH { (self.w[11] >> 16) as f32 / 65535.0 * (-0.5 * q).exp() } else { 0.0 }
    }
}

/// `m` holds the object's three axes in the world, `at` its place.
fn project(s: &Splat, rgb: [f32; 3], m: &[Vec3; 3], at: Vec3, v: &View) -> Option<Flat> {
    let c = at + m[0] * s.pos[0] + m[1] * s.pos[1] + m[2] * s.pos[2] - v.pos;
    let see = |p: Vec3| [p.dot(v.axes[0]), p.dot(v.axes[1]), p.dot(v.axes[2])];
    let [x, y, z] = see(c);
    if z.is_nan() || z <= v.near {
        return None;
    }
    let [i, j, k, w] = s.rot;
    let turn = [
        [1.0 - 2.0 * (j * j + k * k), 2.0 * (i * j + k * w), 2.0 * (i * k - j * w)],
        [2.0 * (i * j - k * w), 1.0 - 2.0 * (i * i + k * k), 2.0 * (j * k + i * w)],
        [2.0 * (i * k + j * w), 2.0 * (j * k - i * w), 1.0 - 2.0 * (i * i + j * j)],
    ];
    let (tx, ty) = (x / z, y / z);
    // far outside of the picture the projection of an ellipsoid is no ellipse; hold its slope as the training code does
    let most = [v.size[0], v.size[1]].map(|n| 1.3 * (0.5 * n + 0.15 * v.size[0]) / v.f);
    let (sx, sy) = (tx.clamp(-most[0], most[0]), ty.clamp(-most[1], most[1]));
    let (mut xx, mut xy, mut yy, mut xz, mut yz, mut zz) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for (t, size) in turn.iter().zip(s.size) {
        let [ax, ay, az] = see((m[0] * t[0] + m[1] * t[1] + m[2] * t[2]) * size);
        let (px, py) = if v.ortho { (v.f * ax, -v.f * ay) } else { (v.f * (ax - sx * az) / z, -v.f * (ay - sy * az) / z) };
        xx += px * px;
        xy += px * py;
        yy += py * py;
        xz += px * az;
        yz += py * az;
        zz += az * az;
    }
    xx += LOW_PASS;
    yy += LOW_PASS;
    let mut alpha = s.alpha;
    if v.lens[0] > 0.0 {
        // out of focus a point becomes a disc; a disc of radius r has the variance r^2 / 4
        let r = v.lens[0] * (1.0 - z / v.lens[1]).abs() * if v.ortho { v.f } else { v.f / z };
        let before = xx * yy - xy * xy;
        xx += r * r * 0.25;
        yy += r * r * 0.25;
        alpha *= (before / (xx * yy - xy * xy)).sqrt();
    }
    let det = xx * yy - xy * xy;
    let (a, b, c) = (yy / det, -xy / det, xx / det);
    let slope = [xz * a + yz * b, xz * b + yz * c];
    let thick = (zz - slope[0] * xz - slope[1] * yz).max(0.0).sqrt().max(1e-5 * z);
    let q = REACH.min(2.0 * (alpha * 400.0).max(1.0).ln());
    let (rx, ry) = ((q * xx).sqrt(), (q * yy).sqrt());
    let mid = if v.ortho { [v.mid[0] + v.f * x, v.mid[1] - v.f * y] } else { [v.mid[0] + v.f * tx, v.mid[1] - v.f * ty] };
    let (lo, hi) = ([mid[0] - rx, mid[1] - ry], [mid[0] + rx, mid[1] + ry]);
    let seen = q > 0.0 && det.is_finite() && lo[0] < v.size[0] && lo[1] < v.size[1] && hi[0] > 0.0 && hi[1] > 0.0;
    // one the camera is about to fly through would fill the picture
    if !seen || (rx.max(ry) > v.size[0] && z < 2.0 * zz.sqrt()) {
        return None;
    }
    let part = |x: f32| ((x / 4.0).clamp(0.0, 1.0) * 65535.0).round() as u32;
    let f = f32::to_bits;
    let w = [
        f(mid[0]), f(mid[1]), f(a), f(b),
        f(c), f(z), f(slope[0]), f(slope[1]),
        f(thick), f(q), part(rgb[0]) | part(rgb[1]) << 16, part(rgb[2]) | ((alpha.clamp(0.0, 1.0) * 65535.0).round() as u32) << 16,
    ];
    Some(Flat { z, lo, hi, w })
}

fn encode(x: f32) -> f32 {
    if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

/// All splats of `bound` as the scene's camera sees them in a picture of `width` x `height`, for
/// [`jolteon_gpu::ResidentScene::write_splats`]: a head, where the list of every tile starts, the splats, the lists.
pub(crate) fn block(bound: &[Bound], scene: &Scene, width: u32, height: u32) -> Vec<u32> {
    let Some(v) = View::new(&scene.camera, width, height) else { return vec![] };
    let mut all: Vec<Flat> = vec![];
    for b in bound {
        let o = &scene.objects[b.object];
        if !o.visible {
            continue;
        }
        let t: Mat4 = o.transform;
        let axis = |x, y, z| t.transform_vector(Vec3::new(x, y, z));
        let m = [axis(1.0, 0.0, 0.0), axis(0.0, 1.0, 0.0), axis(0.0, 0.0, 1.0)];
        let at = t.transform_point(Vec3::ZERO);
        let back = t.inverse();
        let (eye, ahead) = (back.transform_point(v.pos), back.transform_vector(v.axes[2]).normalize());
        let tint = b.tint.map(encode);
        let part: Vec<Flat> = (0..b.data.len())
            .into_par_iter()
            .filter_map(|i| {
                let s = b.data.get(i);
                let dir = if v.ortho { ahead } else { (Vec3::new(s.pos[0], s.pos[1], s.pos[2]) - eye).normalize() };
                let more = b.data.view_rgb(i, dir.to_array());
                let rgb = std::array::from_fn(|c| ((s.rgb[c] + more[c]) * tint[c]).max(0.0));
                project(&s, rgb, &m, at, &v)
            })
            .collect();
        all.extend(part);
    }
    if all.is_empty() {
        return vec![];
    }
    all.par_sort_by(|a, b| a.z.total_cmp(&b.z));
    let (tx, ty) = (width.div_ceil(TILE), height.div_ceil(TILE));
    // every row of tiles by itself, nearest first; a tile that is covered takes no more
    let rows: Vec<(Vec<u32>, Vec<u32>)> = (0..ty)
        .into_par_iter()
        .map(|y| {
            let mut lists: Vec<(f32, Vec<u32>)> = vec![(1.0, vec![]); tx as usize];
            let (top, end) = ((y * TILE) as f32, ((y + 1) * TILE) as f32);
            for (i, s) in all.iter().enumerate().filter(|(_, s)| s.lo[1] < end && s.hi[1] > top) {
                let from = (s.lo[0].max(0.0) as u32) / TILE;
                let to = ((s.hi[0].max(0.0) as u32) / TILE).min(tx - 1);
                for x in from..=to {
                    let (left, list) = &mut lists[x as usize];
                    if *left > CLOSED {
                        list.push(i as u32);
                        *left *= 1.0 - s.covers(x, y);
                    }
                }
            }
            (lists.iter().map(|l| l.1.len() as u32).collect(), lists.into_iter().flat_map(|l| l.1).collect())
        })
        .collect();
    let table = (tx * ty + 1).next_multiple_of(4) as usize;
    let lists = 4 + table + 12 * all.len();
    let mut out = Vec::with_capacity(lists + rows.iter().map(|r| r.1.len()).sum::<usize>() + 4);
    out.extend([tx, ty, (4 + table) as u32 / 4, lists as u32 / 4]);
    let mut n = 0;
    out.push(0);
    for c in rows.iter().flat_map(|r| &r.0) {
        n += c;
        out.push(n);
    }
    out.resize(4 + table, 0);
    all.iter().for_each(|s| out.extend(s.w));
    rows.iter().for_each(|r| out.extend(&r.1));
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        let cam = Camera { pos: Vec3::new(0.0, -5.0, 0.0), target: Vec3::ZERO, fov_y_deg: 90.0, shift_x: 0.1, ..Camera::default() };
        View::new(&cam, 200, 100).unwrap()
    }

    const M: [Vec3; 3] = [Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, 0.0, 1.0)];

    /// A flat splat, twice as wide as high: its place, its size and how its depth changes over the picture.
    #[test]
    fn a_splat_lands_where_the_camera_ray_points() {
        let s = Splat { pos: [1.0, 0.0, 0.5], rot: [0.0, 0.0, 0.0, 1.0], size: [0.2, 1e-4, 0.1], rgb: [0.5; 3], alpha: 1.0 };
        let p = project(&s, s.rgb, &M, Vec3::ZERO, &view()).unwrap();
        let (f, z) = (50.0, 5.0);
        assert!((p.z - z).abs() < 1e-4);
        // the picture's middle is 10 % of its width to the left (lens shift)
        assert!((p.f(0) - (80.0 + f / z)).abs() < 1e-2 && (p.f(1) - (50.0 - 0.5 * f / z)).abs() < 1e-2);
        assert!((1.0 / p.f(2) - (4.0 + LOW_PASS)).abs() < 0.02 && (1.0 / p.f(4) - (1.0 + LOW_PASS)).abs() < 0.02);
        assert!(p.f(6).abs() < 1e-2 && p.f(8) < 0.01, "{} {}", p.f(6), p.f(8));
        // turned by 45 degrees about the upright axis it goes back as fast as it goes right
        let h = std::f32::consts::FRAC_PI_8;
        let t = Splat { pos: [0.0; 3], rot: [0.0, 0.0, h.sin(), h.cos()], ..s };
        let p = project(&t, t.rgb, &M, Vec3::ZERO, &view()).unwrap();
        assert!((p.f(6) * f / z - 1.0).abs() < 0.12, "{}", p.f(6) * f / z);
        // behind the camera there is none
        assert!(project(&Splat { pos: [0.0, -6.0, 0.0], ..s }, s.rgb, &M, Vec3::ZERO, &view()).is_none());
    }

    /// Lists run from near to far, and what lies behind a closed wall of splats is in none.
    #[test]
    fn tiles_list_what_can_be_seen_nearest_first() {
        let wall = |y: f32, size: f32| Splat {
            pos: [0.0, y, 0.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            size: [size, 1e-3, size],
            rgb: [0.5; 3],
            alpha: 0.95,
        };
        let far_first: Vec<Splat> = (0..8)
            .rev()
            .map(|y| wall(y as f32, 40.0))
            .chain([wall(-1.0, 0.1)])
            .collect();
        let camera = Camera {
            pos: Vec3::new(0.0, -5.0, 0.0),
            target: Vec3::ZERO,
            ..Camera::default()
        };
        let mut scene = Scene {
            camera,
            ..Scene::default()
        };
        scene
            .objects
            .push(jolteon_ir::SceneObject::new(1, "scan", 0));
        let bound = [Bound {
            object: 0,
            data: Arc::new(Splats::from_list(&far_first)),
            tint: [1.0; 3],
        }];
        let b = block(&bound, &scene, 60, 60);
        assert_eq!((b[0], b[1], b.len() % 4), (8, 8, 0));
        let list = |x: u32, y: u32| {
            let t = (4 + y * 8 + x) as usize;
            b[(4 * b[3] + b[t]) as usize..(4 * b[3] + b[t + 1]) as usize].to_vec()
        };
        let z = |i: u32| f32::from_bits(b[(4 * b[2] + 12 * i + 5) as usize]);
        // 0.05^3 of the light gets through three walls, less than a 1024th
        assert_eq!(list(0, 0), [1, 2, 3], "the corner sees the walls");
        assert_eq!(list(3, 3), [0, 1, 2, 3], "the middle also sees what stands in front");
        assert!((0..9).map(z).collect::<Vec<_>>().is_sorted());
        scene.objects[0].visible = false;
        assert!(block(&bound, &scene, 60, 60).is_empty());
    }
}

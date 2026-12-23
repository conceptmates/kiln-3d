//! Bodies of fog (`mat volume=`, k86): an object with such a material is not drawn; the box, ellipsoid or cylinder around
//! its mesh goes into the renderer's environment block and follows the object. Particles drawn as fog (`draw=fog`, k102)
//! are such a body too: a box in world space with a grid of densities that is made anew for every frame.

use jolteon_ir::{KilnCloudLayer, KilnFog, KilnFogBody, KilnFogGrid, KilnLand, Mat4, Mesh, Scene, SceneObject, Vec3};

/// Move the fog bodies of `scene` out of its objects; the objects `smoke` stand for particles drawn as fog. Returns a
/// warning when there are too many.
pub(crate) fn take(scene: &mut Scene, smoke: &[usize]) -> Option<String> {
    let mut left_out = 0;
    for oi in 0..scene.objects.len() {
        let o = &scene.objects[oi];
        let Some(mesh) = scene.meshes.get(o.mesh_idx) else {
            continue;
        };
        let mat = o.material_override.or_else(|| mesh.tri_materials.first().copied());
        let Some(m) = mat.and_then(|m| scene.materials.get(m as usize)) else {
            continue;
        };
        let volume = m.textures.kiln_volume;
        let (visible, object) = (o.visible, oi);
        let body = if smoke.contains(&oi) {
            let grid = Some(KilnFogGrid { slot: scene.kiln_fog.grids, ..KilnFogGrid::default() });
            let volume = if volume[0] > 0.0 { volume } else { kiln_io::smoke::PLAIN };
            let (center, half) = (Vec3::ZERO, Vec3::splat(1.0));
            KilnFogBody { object, visible, volume, shape: 3, axis: 2, center, half, transform: Mat4::IDENTITY, grid }
        } else {
            if volume[0] <= 0.0 || mesh.positions.is_empty() {
                continue;
            }
            let (shape, axis, center, half) = shape(&mesh.positions);
            KilnFogBody { object, visible, volume, shape, axis, center, half, transform: o.transform, grid: None }
        };
        scene.objects[oi].visible = false;
        if scene.kiln_fog.bodies.len() < KilnFog::MAX_BODIES {
            scene.kiln_fog.grids += u32::from(body.grid.is_some());
            scene.kiln_fog.bodies.push(body);
        } else {
            left_out += 1;
        }
    }
    (left_out > 0).then(|| {
        format!("{left_out} fog bodies (mat volume=, draw=fog) are not drawn: at most {} per scene", KilnFog::MAX_BODIES)
    })
}

/// The clouds of the scene (`world clouds=`, k125) for the renderer.
pub(crate) fn clouds(scene: &kiln_ir::Scene) -> Option<std::sync::Arc<KilnCloudLayer>> {
    let o = kiln_io::sky::clouds(scene)?;
    let (l, k) = (o.layer, o.lit);
    Some(std::sync::Arc::new(KilnCloudLayer {
        base: l.base,
        thick: l.thick,
        tile: l.tile,
        fine_tile: l.fine_tile,
        wind: o.wind,
        to_sun: k.to_sun,
        sun: k.sun,
        above: k.above,
        below: k.below,
        air: k.air,
        cells: l.cells,
        fine: l.fine,
        clear: o.clear,
    }))
}

/// The ground under the haze (`world fog_over=`, k123): the highest point of the meshes of `objects` over each point of a
/// grid around them, a little smoothed, so haze lies over a boulder and not around it. Holes take the height of their
/// surroundings. `None` when there is nothing to stand on.
pub(crate) fn land(scene: &Scene, objects: &[usize]) -> Option<KilnLand> {
    const N: usize = KilnLand::SIDE;
    let meshes = || objects.iter().filter_map(|o| scene.objects.get(*o)).filter_map(|o| Some((o.transform, scene.meshes.get(o.mesh_idx)?)));
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for (at, m) in meshes() {
        for p in m.positions.iter().map(|p| at.transform_point(*p)) {
            for (a, v) in [p.x, p.y].into_iter().enumerate() {
                (lo[a], hi[a]) = (lo[a].min(v), hi[a].max(v));
            }
        }
    }
    let size = [hi[0] - lo[0], hi[1] - lo[1]];
    if !size.iter().all(|s| s.is_finite() && *s > 1e-4) {
        return None;
    }
    let per_metre = size.map(|s| (N - 1) as f32 / s);
    let mut z = vec![f32::NAN; N * N];
    for (at, m) in meshes() {
        let of = |i: u32| {
            let p = at.transform_point(m.positions[i as usize]);
            [(p.x - lo[0]) * per_metre[0], (p.y - lo[1]) * per_metre[1], p.z]
        };
        for t in &m.indices {
            let [a, b, c] = t.map(of);
            let flat = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if !flat.is_normal() {
                continue; // stands upright
            }
            let range = |k: usize| {
                let (l, h) = (a[k].min(b[k]).min(c[k]), a[k].max(b[k]).max(c[k]));
                ((l - 1e-3).ceil().max(0.0) as usize)..=((h + 1e-3).floor().clamp(0.0, (N - 1) as f32) as usize)
            };
            for y in range(1) {
                for x in range(0) {
                    let (px, py) = (x as f32 - a[0], y as f32 - a[1]);
                    let u = (px * (c[1] - a[1]) - py * (c[0] - a[0])) / flat;
                    let v = (py * (b[0] - a[0]) - px * (b[1] - a[1])) / flat;
                    if u >= -1e-3 && v >= -1e-3 && u + v <= 1.001 {
                        let h = a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]);
                        z[y * N + x] = z[y * N + x].max(h);
                    }
                }
            }
        }
    }
    if z.iter().all(|h| h.is_nan()) {
        return None;
    }
    let near = |z: &[f32], i: usize, w: [f32; 2]| {
        let (x, y) = (i % N, i / N);
        let (mut sum, mut all) = (0.0, 0.0);
        for yy in y.saturating_sub(1)..=(y + 1).min(N - 1) {
            for xx in x.saturating_sub(1)..=(x + 1).min(N - 1) {
                let h = z[yy * N + xx];
                if !h.is_nan() {
                    let k = w[usize::from(xx != x)] * w[usize::from(yy != y)];
                    (sum, all) = (sum + k * h, all + k);
                }
            }
        }
        sum / all
    };
    while z.iter().any(|h| h.is_nan()) {
        z = (0..N * N).map(|i| if z[i].is_nan() { near(&z, i, [1.0, 1.0]) } else { z[i] }).collect();
    }
    let heights: Vec<f32> = (0..N * N).map(|i| near(&z, i, [2.0, 1.0])).collect();
    let top = heights.iter().copied().fold(f32::MIN, f32::max);
    Some(KilnLand { min: lo, per_metre, top, heights })
}

/// The ray tracing scene cannot be empty. When only fog is left to see (or nothing but the world), one triangle without
/// an area stands in, which no ray hits.
pub(crate) fn fill_empty(scene: &mut Scene) {
    let seen = |o: &SceneObject| {
        o.visible && scene.meshes.get(o.mesh_idx).is_some_and(|m| !m.indices.is_empty() && !m.positions.is_empty())
    };
    if scene.objects.iter().any(seen) {
        return;
    }
    let at = scene.kiln_fog.bodies.first().map_or(Vec3::ZERO, |b| b.transform.transform_point(b.center));
    let mut m = Mesh { name: "empty".into(), ..Mesh::default() };
    m.positions = vec![at; 3];
    m.normals = vec![Vec3::new(0.0, 0.0, 1.0); 3];
    m.uvs = vec![jolteon_ir::Vec2::new(0.0, 0.0); 3];
    m.indices = vec![[0, 1, 2]];
    m.tri_materials = vec![0];
    m.bounds = jolteon_ir::Aabb::new(at, at);
    scene.meshes.push(m.into());
    let id = scene.objects.iter().map(|o| o.id).max().unwrap_or(0) + 1;
    scene.objects.push(SceneObject::new(id, "empty".to_string(), scene.meshes.len() - 1));
}

/// Which shape a mesh's vertices describe: 1 = on an ellipsoid, 2 = on the rims (and cap centres) of a cylinder, 0 =
/// anything else, its box. Few corners are enough for a cylinder. With the cylinder's axis (Kiln's own stand along the
/// mesh's y, imported ones along any), and the centre and half size of the bounds.
fn shape(pos: &[Vec3]) -> (u32, usize, Vec3, Vec3) {
    let (mut lo, mut hi) = (pos[0], pos[0]);
    for p in pos {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let (c, h) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
    let unit = |p: &Vec3| {
        let q = *p - c;
        [q.x / h.x.max(1e-6), q.y / h.y.max(1e-6), q.z / h.z.max(1e-6)]
    };
    let len = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    let sphere = pos.len() > 8 && pos.iter().all(|p| (len(&unit(p)) - 1.0).abs() < 0.03);
    let cylinder = |a: usize| {
        pos.iter().all(|p| {
            let u = unit(p);
            let r = len(&[u[(a + 1) % 3], u[(a + 2) % 3]]);
            (u[a].abs() - 1.0).abs() < 1e-3 && (r < 0.15 || (r - 1.0).abs() < 0.18)
        })
    };
    let round = (0..3).find(|&a| pos.len() > 8 && !sphere && cylinder(a));
    (if sphere { 1 } else if round.is_some() { 2 } else { 0 }, round.unwrap_or(2), c, h)
}

#[cfg(test)]
mod tests {
    use super::{land, shape};
    use jolteon_ir::{KilnLand, Mat4, Mesh, Scene, SceneObject, Vec3};

    /// The meshes a scene really gets: a cylinder of Kiln stands along the mesh's y (glTF space).
    #[test]
    fn knows_the_shapes_kiln_makes() {
        let of = |line: &str| {
            let s = kiln_lang::parse(&format!("kiln 1\nscene t\n{line}\n")).unwrap();
            let kiln_ir::MeshSrc::Prim(p) = &s.meshes[0].src else { panic!() };
            let pos: Vec<Vec3> =
                kiln_io::prim::build(p).prims[0].positions.iter().map(|p| Vec3::new(p[0], p[2], -p[1])).collect();
            shape(&pos)
        };
        for verts in [5, 6, 12, 64] {
            let c = of(&format!("mesh m cylinder r=0.4 depth=1.2 verts={verts}"));
            assert_eq!((c.0, c.1), (2, 1), "{verts}");
            assert!((c.3 - Vec3::new(0.4, 0.6, 0.4)).len() < 0.09, "{verts}: {:?}", c.3);
        }
        assert_eq!(of("mesh m sphere r=0.6 segments=48 rings=24").0, 1);
        assert_eq!(of("mesh m cube size=1").0, 0);
    }

    /// A slope with a hole in it, and a table on it: the map follows the slope, crosses the hole and lies on the table.
    #[test]
    fn the_ground_is_the_highest_surface() {
        let sheet = |lo: [f32; 2], hi: [f32; 2], z: &dyn Fn(f32) -> f32| {
            let p = |x: f32, y: f32| Vec3::new(x, y, z(x));
            Mesh {
                positions: vec![p(lo[0], lo[1]), p(hi[0], lo[1]), p(hi[0], hi[1]), p(lo[0], hi[1])],
                indices: vec![[0, 1, 2], [0, 2, 3]],
                ..Mesh::default()
            }
        };
        let slope = |x: f32| 0.5 * x;
        let mut s = Scene::default();
        for m in [
            sheet([0.0, 0.0], [100.0, 40.0], &slope),
            sheet([0.0, 40.0], [48.0, 50.0], &slope),
            sheet([52.0, 40.0], [100.0, 50.0], &slope),
            sheet([0.0, 50.0], [100.0, 100.0], &slope),
            sheet([20.0, 10.0], [40.0, 30.0], &|_| 30.0),
        ] {
            s.meshes.push(m.into());
            s.objects.push(SceneObject::new(s.objects.len() as u32 + 1, String::new(), s.meshes.len() - 1));
        }
        let up = Mat4::from_translation(Vec3::new(-50.0, 0.0, 7.0));
        s.objects.iter_mut().for_each(|o| o.transform = up);
        let l = land(&s, &[0, 1, 2, 3, 4]).unwrap();
        assert_eq!((l.min, l.heights.len()), ([-50.0, 0.0], KilnLand::SIDE.pow(2)));
        let at = |x: f32, y: f32| {
            // between the four around it, as the renderers read it
            let of = |v: f32, a: usize| (v - l.min[a]) * l.per_metre[a];
            let (u, v) = (of(x, 0), of(y, 1));
            let h = |i: usize, j: usize| l.heights[(v as usize + j) * KilnLand::SIDE + u as usize + i];
            let row = |j: usize| h(0, j) + (h(1, j) - h(0, j)) * u.fract();
            row(0) + (row(1) - row(0)) * v.fract()
        };
        for (x, y, z) in [(-30.0, 70.0, 17.0), (30.0, 90.0, 47.0), (0.0, 45.0, 32.0), (-20.0, 20.0, 37.0)] {
            assert!((at(x, y) - z).abs() < 0.6, "{x} {y}: {} instead of {z}", at(x, y));
        }
        assert!((l.top - 57.0).abs() < 0.5, "{}", l.top);
        assert!(land(&s, &[]).is_none());
    }

    #[test]
    fn finds_the_shape_from_the_vertices() {
        let ring = |r: f32, z: f32| {
            (0..16).map(move |i| {
                let a = i as f32 * std::f32::consts::TAU / 16.0;
                Vec3::new(2.0 + 3.0 * r * a.cos(), r * a.sin(), z)
            })
        };
        let cyl: Vec<Vec3> = ring(1.0, 0.0).chain(ring(1.0, 5.0)).collect();
        assert_eq!((shape(&cyl).0, shape(&cyl).1), (2, 2));
        assert_eq!(shape(&cyl).3, Vec3::new(3.0, 1.0, 2.5));
        let ball: Vec<Vec3> = (0..=8)
            .flat_map(|k| {
                let t = k as f32 * std::f32::consts::PI / 8.0;
                ring(t.sin(), t.cos())
            })
            .collect();
        assert_eq!(shape(&ball).0, 1);
        let cube: Vec<Vec3> =
            (0..24).map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2 & 1) as f32)).collect();
        assert_eq!(shape(&cube).0, 0);
    }
}

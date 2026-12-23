//! k132: the light of a closed room for `fast` (`world room_light=`). `fast` knows no light from walls: it lights a room with
//! the sky, straight through the walls, so everything indoors is blue and too bright. Here the path tracer takes one small 360
//! picture in the middle of the room, and `fast` uses that in place of the sky: for the soft light and for what mirrors show of
//! things that are not on screen. One place stands for the whole room: a wall beside the window gets the same soft light as a dark corner.
use crate::error::{gpu_err, Result};
use crate::source::FrameDeltas;
use jolteon_cpu::env::BakedEnv;
use jolteon_gpu::{render_scene_gpu_uploaded, GpuContext, KilnRoom, ResidentScene};
use jolteon_ir::material::LOBE_UNLIT;
use jolteon_ir::{Camera, CameraProjection, DenoiseMode, EnvConfig, EnvPreset, KilnLens, RenderConfig, Scene, SceneObject, Texture2D, Vec3};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::hash::{Hash, Hasher};

/// Rows of the 360 picture, twice as many columns.
pub(crate) const ROWS: usize = 256;
/// Width and height of its four smaller copies, for all but sharp mirrors.
pub(crate) const COPIES: [[usize; 2]; 4] = [[256, 128], [128, 64], [64, 32], [32, 16]];
/// Share of sky overhead ([`open`]) up to which a place is a room, and from which it is outdoors. What is open to the side does
/// not count: a film set or a doll's house without a front is a room.
const OPEN: [f32; 2] = [0.4, 0.7];
/// The same for the share of sky in all directions: walls all around make a room of a yard, of a set seen from above, and of what
/// lies under a glass roof. A field has 0.5, the foot of a house wall 0.3 to 0.4, a yard or a room of 4 x 4 m without its roof 0.25.
const AROUND: [f32; 2] = [0.25, 0.33];
/// Where the picture is taken, as a part of the way from the camera to what it looks at: the first, or further in where the
/// first still stands before the open front of a set.
const WAY: [f32; 3] = [0.6, 0.75, 0.88];

/// What a room looks like from one place at one moment.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Room {
    pub at: Vec3,
    /// Outdoors it is the world that lights the scene, as without rooms.
    pub outdoors: bool,
    pub open: f32,
    pub sh: [Vec3; 9],
    /// The smaller copies of the picture, one after the other, and the picture itself.
    pub px: Vec<[f32; 4]>,
}

/// Samples per pixel of the 360 picture: more when a mirror shows it as it is. (512 rows of 16 samples look nearly the same in a
/// chrome ball and cost four times as much.)
fn samples(scene: &Scene) -> u32 {
    let mirror = |m: &jolteon_ir::Material| m.pbr.base_metalness > 0.5 && m.pbr.specular_roughness < 0.1 && m.textures.metallic_roughness.is_none();
    if scene.materials.iter().any(mirror) { 32 } else { 16 }
}

/// How the last `fast` render was lit by its room ([`crate::Session::last_room`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RoomStats {
    /// The place of the 360 picture (m).
    pub at: [f32; 3],
    /// Share of sky overhead: 0 in a room, 1 on a field.
    pub open: f32,
    /// Pictures taken for this frame, and the ms they took. Part of [`crate::FrameTiming::update_ms`].
    pub taken: u32,
    pub ms: f64,
}

impl Room {
    /// The world alone, as it lights a scene outdoors. `reflect`: its `world reflect=` (k48).
    pub fn world(env: &BakedEnv, reflect: f32, rows: usize) -> Self {
        let turn = env.rotation_rad / TAU;
        let mut px = vec![];
        for (i, [w, h]) in COPIES.into_iter().chain([[2 * rows, rows]]).enumerate() {
            // a sharp mirror of a place that is half outdoors shows the world a little soft
            let Some((mw, mh, m)) = env.spec_mips.get(if i == 4 { 1 } else { i + 1 }).or(env.spec_mips.last()) else {
                px.resize(px.len() + w * h, [0.0; 4]);
                continue;
            };
            for y in 0..h {
                let v = (y as f32 + 0.5) / h as f32;
                let up = (PI * v).cos();
                for x in 0..w {
                    let u = ((x as f32 + 0.5) / w as f32 + turn).rem_euclid(1.0);
                    let c = if reflect > 0.0 {
                        // `kiln_reflect_sky` in shaders.metal
                        let k = reflect * (0.03 + 0.97 * (up + 0.2).clamp(0.0, 1.0));
                        Vec3::new(0.92 * k, 0.94 * k, k)
                    } else {
                        m[((v * *mh as f32) as usize).min(mh - 1) * mw + ((u * *mw as f32) as usize).min(mw - 1)]
                    };
                    px.push([c.x, c.y, c.z, 0.0]);
                }
            }
        }
        Self { at: Vec3::ZERO, outdoors: true, open: 1.0, sh: env.sh_l2, px }
    }

    /// Between two: `t` = 0 this one, 1 `to`.
    pub fn mix(&self, to: &Self, t: f32) -> Self {
        let l = |a: Vec3, b: Vec3| a * (1.0 - t) + b * t;
        Self {
            at: if self.outdoors { to.at } else if to.outdoors { self.at } else { l(self.at, to.at) },
            outdoors: self.outdoors && to.outdoors,
            open: self.open * (1.0 - t) + to.open * t,
            sh: std::array::from_fn(|i| l(self.sh[i], to.sh[i])),
            px: self.px.iter().zip(&to.px).map(|(a, b)| std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t)).collect(),
        }
    }
}

/// The moments whose pictures light frame `f`, and how far it is from the first to the second: one each second of a cut, so
/// that any frame drawn alone looks as in the film. `same(a)`: frame `a` is in the same cut as `f`.
pub(crate) fn moments(f: i64, (start, end): (i64, i64), fps: f64, same: impl Fn(i64) -> bool) -> (i64, Option<(i64, f32)>) {
    let step = (fps.round() as i64).clamp(1, 240);
    let g = start + (f - start).div_euclid(step) * step;
    let a = (g..f).rev().take_while(|a| same(*a)).last().unwrap_or(f);
    let b = g + step;
    let next = f > a && b <= end && (f + 1..=b).all(same);
    (a, next.then(|| (b, (f - a) as f32 / (b - a) as f32)))
}

/// How far soft light is held off by what stands near (m), and how much of it stays in the deepest corner: one place knows
/// nothing of the underside of a table.
pub(crate) const CONTACT: [f32; 2] = [1.0, 0.2];

/// Tells two poses of a scene apart.
pub(crate) fn pose_key(d: &FrameDeltas) -> u64 {
    struct Text(std::collections::hash_map::DefaultHasher);
    impl std::fmt::Write for Text {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            s.hash(&mut self.0);
            Ok(())
        }
    }
    let mut h = Text(Default::default());
    let _ = std::fmt::Write::write_fmt(&mut h, format_args!("{d:?}"));
    h.0.finish()
}

/// Whether the camera may stand in a room, or look into one: the boxes around the objects hide most of the sky somewhere along
/// its view. Costs no GPU work; [`take`] looks properly.
pub(crate) fn maybe(scene: &Scene) -> bool {
    let boxes = boxes(scene);
    let cam = &scene.camera;
    let fwd = (cam.target - cam.pos).normalize();
    [0.0, 1.0, 3.0, 8.0, 20.0].iter().any(|s| {
        let p = cam.pos + fwd * *s;
        let n = 128;
        let hit = (0..n).filter(|i| boxes.iter().any(|b| meets(p, spread(*i, n), b))).count();
        hit as f32 > 0.6 * n as f32
    })
}

/// The boxes around the objects that keep light off: not those that cast no shadows, nor those with a picture that shines by
/// itself.
fn boxes(scene: &Scene) -> Vec<[Vec3; 2]> {
    let unlit = |o: &SceneObject| {
        let id = o.material_override.or_else(|| scene.meshes.get(o.mesh_idx)?.tri_materials.first().copied());
        id.and_then(|i| scene.materials.get(i as usize)).is_some_and(|m| m.pbr.flags & LOBE_UNLIT != 0)
    };
    scene
        .objects
        .iter()
        .filter(|o| o.visible && o.casts_shadow && !unlit(o))
        .filter_map(|o| {
            let b = scene.meshes.get(o.mesh_idx).map(|m| m.bounds).filter(|b| b.is_valid())?;
            let c = (0..8).map(|i| {
                let p = |k: usize, lo: f32, hi: f32| if i >> k & 1 == 0 { lo } else { hi };
                o.transform.transform_point(Vec3::new(p(0, b.min.x, b.max.x), p(1, b.min.y, b.max.y), p(2, b.min.z, b.max.z)))
            });
            c.map(|p| [p, p]).reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])])
        })
        .collect()
}

/// Direction `i` of `n` spread evenly over the sphere.
fn spread(i: usize, n: usize) -> Vec3 {
    let z = 1.0 - (2.0 * i as f32 + 1.0) / n as f32;
    let (r, a) = ((1.0 - z * z).sqrt(), i as f32 * 2.399_963_2);
    Vec3::new(r * a.cos(), r * a.sin(), z)
}

fn meets(p: Vec3, d: Vec3, b: &[Vec3; 2]) -> bool {
    let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
    for (p, d, lo, hi) in [(p.x, d.x, b[0].x, b[1].x), (p.y, d.y, b[0].y, b[1].y), (p.z, d.z, b[0].z, b[1].z)] {
        let d = if d.abs() < 1e-9 { 1e-9 } else { d };
        let (a, c) = ((lo - p) / d, (hi - p) / d);
        (t0, t1) = (t0.max(a.min(c)), t1.min(a.max(c)));
    }
    t0 <= t1
}

/// How much sky a 360 picture with these distances shows: within 50 degrees of straight up, as it would light the ground, and in
/// all directions.
fn open(depth: &[f32], w: usize) -> [f32; 2] {
    let h = (depth.len() / w.max(1)).max(1);
    let part = |weight: &dyn Fn(f32) -> f32| {
        let row = |y: usize| weight(PI * (y as f32 + 0.5) / h as f32);
        let sky: f32 = depth.iter().enumerate().filter(|(_, d)| !(d.is_finite() && **d < 1e9)).map(|(i, _)| row(i / w)).sum();
        sky / (0..h).map(|y| row(y) * w as f32).sum::<f32>()
    };
    [part(&|a| if a < 50f32.to_radians() { a.sin() * a.cos() } else { 0.0 }), part(&f32::sin)]
}

/// Take the picture for the scene as it stands, for its camera.
pub(crate) fn take(ctx: &GpuContext, scene: &mut Scene, resident: &ResidentScene, mut cfg: RenderConfig, world: &Room) -> Result<Room> {
    cfg.denoise = DenoiseMode::Off;
    (cfg.oidn, cfg.transparent_bg, cfg.strict) = (false, false, false);
    let rows = world.px.len() - KilnRoom::COPIES;
    let rows = (rows as f32 / 2.0).sqrt().round() as u32;
    let (own, spp) = (scene.camera, samples(scene));
    let glare = scene.glare.take();
    ctx.skip_audit(true);
    // `light`: what a surface at the camera sees, not what a camera sees (`kiln_eye_is_surface`)
    let mut shoot = |cam: Camera, w: u32, h: u32, spp: u32, light: bool| {
        scene.camera = cam;
        cfg.kiln_eye_is_surface = light;
        (cfg.width, cfg.height, cfg.spp) = (w, h, spp);
        render_scene_gpu_uploaded(ctx, resident.gpu(), scene, &cfg).map(|o| o.buffers).map_err(gpu_err)
    };
    let mut go = || {
        // free air between the camera and what it looks at, in the room that fills most of the picture: a look through a
        // door is lit by the room on this side
        let fwd = (own.target - own.pos).normalize();
        let ahead = if matches!(own.projection, CameraProjection::Perspective) {
            let b = shoot(Camera { f_stop: 0.0, ..own }, 33, 19, 1, false)?;
            let mut all: Vec<f32> = b.depth.iter().map(|d| if d.is_finite() { *d } else { 1e9 }).collect();
            let middle = all.get(9 * 33 + 16).copied().unwrap_or(1e9);
            all.sort_by(f32::total_cmp);
            let d = all.get(all.len() / 2).map_or(middle, |m| m.min(middle));
            if d < 1e9 { d } else { 0.0 }
        } else {
            0.0
        };
        let round = |at: Vec3| Camera {
            pos: at,
            target: at + Vec3::new(0.0, 1.0, 0.0),
            up: Vec3::Z,
            z_near: 0.001,
            f_stop: 0.0,
            shift_x: 0.0,
            shift_y: 0.0,
            // the world's picture starts at +X and turns to the left
            projection: CameraProjection::Lens(KilnLens { kind: 1, p: [FRAC_PI_2, FRAC_PI_2 - TAU, -FRAC_PI_2, FRAC_PI_2, 0.0, 0.0, 0.0, 0.0], ..Default::default() }),
            ..own
        };
        let mut best: Option<(Vec3, [f32; 2])> = None;
        for way in WAY {
            let at = own.pos + fwd * (way * ahead);
            let sky = open(&shoot(round(at), 64, 32, 1, true)?.depth, 64);
            if best.is_none_or(|(_, b)| sky[0] < OPEN[0] && (b[0] > OPEN[0] || sky[1] < b[1])) {
                best = Some((at, sky));
            }
            if ahead == 0.0 || sky[1] < 0.2 {
                break;
            }
        }
        let (at, [sky, around]) = best.unwrap_or((own.pos, [1.0; 2]));
        let inside = |sky: f32, [a, b]: [f32; 2]| ((b - sky) / (b - a)).clamp(0.0, 1.0);
        let t = inside(sky, OPEN).max(inside(around, AROUND));
        if t == 0.0 {
            return Ok(Room { at, open: sky, ..world.clone() });
        }
        // lamps and sun light the surfaces of `fast` by themselves: the picture is of all other light
        let b = shoot(round(at), 2 * rows, rows, spp, true)?;
        let px = b.beauty.iter().flat_map(|c| [c.x, c.y, c.z, 1.0]).collect();
        let preset = EnvPreset::Hdri(Texture2D::from_rgba32f("room", b.width, b.height, px));
        // no sun is taken out of it: the scene's lights shine by themselves
        let env = BakedEnv::build_kiln(&EnvConfig { preset, exposure_ev: 0.0, rotation_deg: 0.0, bg_blur: 0.0, bg_exposure_ev: 0.0 }, 1e9).0;
        // half open places lie between the world and the room, so that a walk out of the door does not jump
        let mut room = Room { at, ..Room::world(&env, 0.0, rows as usize) };
        for (to, c) in room.px[KilnRoom::COPIES..].iter_mut().zip(&b.beauty) {
            *to = [c.x, c.y, c.z, 0.0];
        }
        Ok(Room { outdoors: false, open: sky, ..world.mix(&room, t * t * (3.0 - 2.0 * t)) })
    };
    let r = go();
    (scene.camera, scene.glare) = (own, glare);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_moment_each_second_of_a_cut() {
        // 24 fps, frames 1..=100, the camera changes at 30 and at 60
        let cut = |a: i64| [30, 60].iter().filter(|c| a >= **c).count();
        let m = |f: i64| moments(f, (1, 100), 24.0, |a| cut(a) == cut(f));
        assert_eq!(m(1), (1, None));
        assert_eq!(m(13), (1, Some((25, 0.5))));
        assert_eq!(m(27), (25, None)); // the next moment lies behind the cut
        assert_eq!(m(30), (30, None));
        assert_eq!(m(39), (30, Some((49, 9.0 / 19.0))));
        assert_eq!(m(97), (97, None));
        assert_eq!(m(99), (97, None)); // no moment after the end
    }

    #[test]
    fn a_room_is_told_from_a_field() {
        // a picture by what is seen in the direction `up` (degrees above the horizon) and `turn` (0 to 1 around)
        let see = |sky: &dyn Fn(f32, f32) -> bool| -> [f32; 2] {
            let d: Vec<f32> = (0..64 * 32).map(|i| if sky(90.0 - (i / 64) as f32 * 180.0 / 31.0, (i % 64) as f32 / 64.0) { f32::INFINITY } else { 2.0 }).collect();
            open(&d, 64)
        };
        assert_eq!(see(&|_, _| false), [0.0, 0.0]);
        let field = see(&|up, _| up > 0.0);
        assert!(field[0] > 0.999 && (field[1] - 0.5).abs() < 0.01, "{field:?}");
        // a set with a roof and no front: a room; the foot of a high wall outdoors: not
        let set = see(&|up, turn| turn < 0.25 && up.abs() < 45.0);
        assert!((set[0] - 0.037).abs() < 0.015 && (set[1] - 0.177).abs() < 0.02, "{set:?}");
        let wall = see(&|up, turn| up > 0.0 && (turn < 0.5 || up > 80.0));
        assert!(wall[0] > 0.5, "{wall:?}");
        let b = [Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)];
        assert!((0..128).all(|i| meets(Vec3::ZERO, spread(i, 128), &b)));
        let below = (0..128).filter(|i| meets(Vec3::new(0.0, 0.0, 1.001), spread(*i, 128), &b)).count();
        assert!((50..=64).contains(&below), "{below}");
    }

    #[test]
    fn a_walk_out_of_the_door_fades() {
        let env = BakedEnv::build_kiln(&EnvConfig { preset: EnvPreset::Solid(Vec3::new(0.2, 0.4, 0.8)), exposure_ev: 0.0, rotation_deg: 0.0, bg_blur: 0.0, bg_exposure_ev: 0.0 }, 10.0).0;
        let world = Room::world(&env, 0.0, 64);
        assert_eq!(COPIES.iter().map(|[w, h]| w * h).sum::<usize>(), KilnRoom::COPIES);
        assert_eq!(world.px.len(), KilnRoom::COPIES + 128 * 64);
        assert!(world.px.iter().all(|p| (p[2] - 0.8).abs() < 1e-3), "{:?}", world.px[0]);
        let at = Vec3::new(1.0, 2.0, 1.5);
        let room = Room { at, outdoors: false, open: 0.0, sh: [Vec3::ZERO; 9], px: vec![[0.0; 4]; world.px.len()] };
        let door = room.mix(&world, 0.25);
        assert!(!door.outdoors && door.at == at && (door.px[7][2] - 0.2).abs() < 1e-3);
        assert!(world.mix(&world, 0.5).outdoors);
        // `world reflect=`: bright above, dark below
        let sky = Room::world(&env, 2.0, 64);
        assert!((sky.px[0][2] - 2.0).abs() < 1e-3 && (sky.px[256 * 127][2] - 0.06).abs() < 1e-3);
    }
}

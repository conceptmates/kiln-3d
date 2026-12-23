//! The camera of an IR scene as the renderer's camera: everything a glTF camera cannot say (shift, long lenses,
//! animated lens, focus and f-stop, cuts between cameras, panoramas, rays written as code, the eyes of a stereo pair).
use jolteon_ir::{Camera, CameraProjection, KilnLens, KilnRays, Mat4, Vec3};
use kiln_ir::camera::{Eyes, Layout, RayCode};
use kiln_ir::{Id, ObjKind, Object, Proj, Prop, Scene, SensorFit, Track};
use std::sync::Arc;

/// Points of a ray table, across and up. Between them the ray is interpolated: 2 px at 1080p.
const TABLE: [u32; 2] = [961, 541];

/// Which picture of a stereo camera is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Half {
    pub(crate) right: bool,
}

/// The parts of the scene's cameras the glTF path does not know.
#[derive(Default)]
pub(crate) struct Lens {
    /// The IR drives the camera of every frame.
    on: bool,
    pub(crate) eye: Option<Half>,
    /// Keys the camera moves amount to.
    pub(crate) keys: Vec<Track>,
    code: Option<(Id, RayCode)>,
    table: Option<([f32; 5], Arc<KilnRays>)>,
}

fn cam(o: &Object) -> Option<&kiln_ir::Camera> {
    match &o.kind {
        ObjKind::Camera(c) => Some(c),
        _ => None,
    }
}

fn tracks<'a>(s: &'a Scene, keys: &'a [Track], id: Id) -> impl Iterator<Item = &'a Track> {
    s.clips
        .iter()
        .flat_map(|c| &c.tracks)
        .chain(keys)
        .filter(move |t| t.target == id && matches!(t.prop, Prop::Lens | Prop::Fstop | Prop::Focus | Prop::Shift))
}

/// Whether width is the fitted side, and its size on the sensor (mm): Blender's rule.
fn fitted(c: &kiln_ir::Camera, aspect: f32) -> (bool, f32) {
    let wide = match c.fit {
        SensorFit::Auto => aspect >= 1.0,
        SensorFit::Horizontal => true,
        SensorFit::Vertical => false,
    };
    (wide, if c.fit == SensorFit::Vertical { c.sensor_height } else { c.sensor })
}

impl Lens {
    /// `keys`: what the camera moves amount to; they count over the scene's own.
    pub(crate) fn new(s: &Scene, keys: Vec<Track>) -> Lens {
        let start = s.active_camera(s.timeline.start);
        let used = |id: Id| Some(id) == start || s.timeline.shots.iter().any(|t| t.camera == Some(id));
        // the glTF path looks through the first camera
        let first = s.objects.iter().find(|o| cam(o).is_some()).map(|o| o.id);
        let on = start != first
            || s.timeline.shots.iter().any(|t| t.camera.is_some_and(|c| Some(c) != start))
            || s.objects.iter().filter(|o| used(o.id)).any(|o| {
                cam(o).is_some_and(|c| {
                    c.proj == Proj::Pano
                        || c.proj == Proj::Custom
                        || c.shift != [0.0; 2]
                        || c.stereo.is_some()
                        // the glTF loader stops at 5 degrees
                        || (c.proj == Proj::Persp && c.lens > 5.0 * c.sensor)
                        || c.dof.as_ref().is_some_and(|d| d.focus_obj.is_some())
                        || tracks(s, &keys, o.id).next().is_some()
                })
            });
        Lens { on, keys, ..Lens::default() }
    }

    /// The stereo pair of the camera at `frame`.
    pub(crate) fn stereo<'a>(&self, s: &'a Scene, frame: i32) -> Option<&'a kiln_ir::camera::Stereo> {
        cam(s.object(s.active_camera(frame)?)?)?.stereo.as_ref()
    }

    /// The camera at `frame` of a shutter around frame `mid`. `base`: the glTF camera; `world`: matrices of the IR
    /// objects at `frame`; `aspect` of the whole picture.
    pub(crate) fn camera(
        &mut self,
        s: &Scene,
        [mid, frame]: [f32; 2],
        aspect: f32,
        base: Camera,
        world: impl Fn(Id) -> Option<Mat4>,
    ) -> Option<(Camera, Option<Arc<KilnRays>>)> {
        if !self.on {
            return None;
        }
        let id = s.active_camera(mid.round() as i32)?;
        let mut c = cam(s.object(id)?)?.clone();
        let pulled = self.keys.iter().any(|t| t.target == id && t.prop == Prop::Focus);
        if let Some(d) = c.dof.as_mut().filter(|_| pulled) {
            d.focus_obj = None;
        }
        for t in tracks(s, &self.keys, id) {
            // Cycles and EEVEE zoom within the shutter, the rest is taken from its middle
            let v = kiln_io::extras::sample_at(t, if t.prop == Prop::Lens && t.interp != kiln_ir::Interp::Step { frame } else { mid }, s.timeline.fps);
            match (t.prop, &mut c.dof) {
                (Prop::Lens, _) => c.lens = v[0],
                (Prop::Shift, _) => c.shift = [v[0], v[1]],
                (Prop::Focus, Some(d)) => d.focus = v[0],
                (Prop::Fstop, Some(d)) => d.fstop = v[0],
                _ => {}
            }
        }
        let stereo = c.stereo.filter(|_| self.eye.is_some());
        let aspect = match stereo.map(|s| s.layout) {
            Some(Layout::Sbs) => aspect * 0.5,
            Some(Layout::Tb) => aspect * 2.0,
            _ => aspect,
        };
        let (wide, size) = fitted(&c, aspect);
        let eye = match (stereo, self.eye) {
            (Some(s), Some(h)) => s.eye(h.right, c.lens, c.sensor),
            _ => Default::default(),
        };
        let turning = stereo.is_some_and(|s| s.spherical);

        let m = world(id)?;
        let dir = |v| m.transform_vector(v).normalize();
        let (right, up, fwd) = (dir(Vec3::X), dir(Vec3::Y), dir(Vec3::new(0.0, 0.0, -1.0)));
        let mut pos = m.transform_point(Vec3::ZERO);
        let mut look = fwd;
        if !turning {
            pos += right * eye.x;
            look = fwd * eye.yaw.cos() - right * eye.yaw.sin();
            c.shift[0] += eye.shift;
        }
        let mut cam = Camera {
            pos,
            target: pos + look * 5.0,
            up: if up.len_sq() > 1e-4 { up } else { Vec3::Z },
            focal_length_mm: c.lens,
            sensor_width_mm: c.sensor,
            // rays need no near plane: only a written `clip=` cuts
            z_near: c.near(kiln_ir::Mode::Pt),
            z_far: c.clip[1],
            ..base
        };
        let half = 0.5 * size / c.lens.max(1e-3);
        cam.fov_y_deg = (2.0 * (if wide { half / aspect } else { half }).atan()).to_degrees();
        (cam.shift_x, cam.shift_y) = match c.proj {
            Proj::Persp | Proj::Ortho if wide => (c.shift[0], c.shift[1] * aspect),
            Proj::Persp | Proj::Ortho => (c.shift[0] / aspect, c.shift[1]),
            _ => (c.shift[0], c.shift[1]),
        };
        cam.f_stop = 0.0;
        if let Some(d) = &c.dof {
            cam.f_stop = d.fstop.max(1e-3);
            // Blender measures the focus object along the view axis, a panorama in a straight line
            let far = d.focus_obj.and_then(&world).map(|w| w.transform_point(Vec3::ZERO) - m.transform_point(Vec3::ZERO));
            cam.focus_distance = match far {
                Some(v) if c.proj == Proj::Pano => v.len(),
                Some(v) => v.dot(fwd).abs(),
                None => d.focus,
            };
            cam.aperture_blades = d.blades;
            cam.aperture_rotation = d.rotation;
            cam.aperture_ratio = d.ratio;
        }
        let mut rays = None;
        cam.projection = match (c.proj, c.pano) {
            (Proj::Pano, Some(p)) => {
                let mm = if wide { [size, size / aspect] } else { [size * aspect, size] };
                let l = p.numbers(mm);
                // what one pixel sees in the middle, for texture filtering and the detail of particles
                let see = match p.name() {
                    "equirect" => (l[3] - l[2]).abs(),
                    "fisheye" => l[0],
                    "equisolid" => mm[1] / l[1].max(1e-3),
                    "poly" => (mm[1] * l[2]).abs(),
                    "mirror" => 4.0,
                    "cylinder" => (l[3] - l[2]).abs(),
                    _ => std::f32::consts::FRAC_PI_2,
                };
                cam.fov_y_deg = (2.0 * (0.5 * see).atan()).to_degrees().clamp(0.1, 170.0);
                let s = stereo.filter(|_| turning);
                CameraProjection::Lens(KilnLens {
                    kind: p.kind(),
                    p: l,
                    eye: if turning { eye.x } else { 0.0 },
                    converge: s.filter(|s| s.mode != Eyes::Parallel).map_or(0.0, |s| s.converge),
                    poles: s.and_then(|s| s.poles).unwrap_or_default(),
                })
            }
            (Proj::Custom, _) => {
                rays = Some(self.table(id, c.ray.as_deref()?, [aspect, c.lens, c.sensor, mid / s.timeline.fps.max(1e-3), mid])?);
                CameraProjection::Rays { size: TABLE }
            }
            (Proj::Ortho, _) => CameraProjection::Orthographic {
                ortho_scale: if wide { c.ortho_scale } else { c.ortho_scale * aspect },
            },
            _ => CameraProjection::Perspective,
        };
        Some((cam, rays))
    }

    fn table(&mut self, id: Id, src: &str, mut at: [f32; 5]) -> Option<Arc<KilnRays>> {
        if self.code.as_ref().is_none_or(|(i, _)| *i != id) {
            self.code = Some((id, RayCode::new(src).ok()?));
            self.table = None;
        }
        let (_, code) = self.code.as_ref()?;
        if !code.moves() {
            at[3] = 0.0;
            at[4] = 0.0;
        }
        if let Some((_, t)) = self.table.as_ref().filter(|(k, _)| *k == at) {
            return Some(t.clone());
        }
        use rayon::prelude::*;
        let [w, h] = TABLE.map(|v| v as usize);
        let mut rays = vec![[[0.0f32; 4]; 2]; w * h];
        rays.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, r) in row.iter_mut().enumerate() {
                let (u, v) = (x as f32 / (w - 1) as f32, y as f32 / (h - 1) as f32);
                if let Some((o, d)) = code.ray(u, v, at[0], at[1], at[2], at[3], at[4]) {
                    *r = [[o[0], o[1], -o[2], 1.0], [d[0], d[1], -d[2], 1.0]];
                }
            }
        });
        let t = Arc::new(KilnRays { rays });
        self.table = Some((at, t.clone()));
        Some(t)
    }
}

/// Where in the picture (0..1 from the left and the bottom) a panorama shows direction `d` (right, up, forward).
pub(crate) fn point(l: &KilnLens, d: Vec3) -> Option<[f32; 2]> {
    let (p, mm) = kiln_ir::camera::Pano::from_numbers(l.kind, l.p)?;
    let q = p.point([f64::from(d.x), f64::from(d.y), -f64::from(d.z)], mm)?;
    Some(q.map(|v| v as f32))
}

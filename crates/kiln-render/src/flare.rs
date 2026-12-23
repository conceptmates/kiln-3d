//! What a compositor graph needs to know about the frame: its number, and where the light of each lens flare is and how
//! much of it the lens sees.

use crate::error::{gpu_err, input_err, Result};
use jolteon_gpu::{render_realtime_step_gpu, GpuContext, GpuRealtimeSession, ResidentScene};
use jolteon_ir::{Camera, CameraProjection, Light, LightKind, RenderConfig, Scene, Vec3};
use kiln_comp::look::Flare;
use kiln_comp::{FlareLight, Graph, Op, Shot};

/// Pixels per side and field of view (degrees) of the small view at a light that measures how much of it is hidden.
const PROBE: u32 = 32;
const PROBE_FOV: f32 = 1.5;

fn dot(a: Vec3, b: Vec3) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x)
}

fn unit(a: Vec3) -> Vec3 {
    let l = dot(a, a).sqrt().max(1e-20);
    Vec3::new(a.x / l, a.y / l, a.z / l)
}

/// Unit direction from the camera to the light, and its distance.
fn towards(l: &Light, from: Vec3) -> (Vec3, f32) {
    if let LightKind::Sun { .. } = l.kind {
        return (unit(Vec3::new(-l.dir.x, -l.dir.y, -l.dir.z)), f32::INFINITY);
    }
    let d = Vec3::new(l.pos.x - from.x, l.pos.y - from.y, l.pos.z - from.z);
    (unit(d), dot(d, d).sqrt())
}

/// Where direction `d` lands in the frame (fractions, y up). `None`: behind the camera, or no perspective.
///
/// A direction straight ahead is the middle; one at the vertical half angle is the top edge.
fn project(c: &Camera, d: Vec3, aspect: f32) -> Option<[f32; 2]> {
    if !matches!(c.projection, CameraProjection::Perspective) {
        return None;
    }
    let f = unit(Vec3::new(c.target.x - c.pos.x, c.target.y - c.pos.y, c.target.z - c.pos.z));
    let r = unit(cross(f, c.up));
    let u = cross(r, f);
    let z = dot(d, f);
    let t = (c.fov_y_deg.to_radians() * 0.5).tan();
    (z > 1e-3).then(|| {
        [
            0.5 + 0.5 * dot(d, r) / (z * t * aspect) - c.shift_x,
            0.5 + 0.5 * dot(d, u) / (z * t) - c.shift_y,
        ]
    })
}

/// 1 inside the frame, falling to 0 just outside it: a lens hood keeps the light off the glass there.
fn in_frame(at: [f32; 2]) -> f32 {
    let m = at.iter().map(|x| (x * 2.0 - 1.0).abs()).fold(0.0, f32::max);
    let u = ((m - 1.0) / 0.15).clamp(0.0, 1.0);
    1.0 - u * u * (3.0 - 2.0 * u)
}

fn pick<'a>(scene: &'a Scene, name: &str, f: &Flare) -> Result<&'a Light> {
    let hint = "name a light of the scene (light=Sun), or a fixed place (at=0.2,0.8)";
    match &f.light {
        Some(l) => scene
            .lights
            .iter()
            .find(|x| &x.name == l)
            .ok_or_else(|| input_err(format!("comp {name}: no light '{l}' ({hint})"))),
        None => scene
            .lights
            .iter()
            .find(|x| matches!(x.kind, LightKind::Sun { .. }))
            .ok_or_else(|| input_err(format!("comp {name}: the scene has no sun ({hint})"))),
    }
}

/// The [`Shot`] of `g` for this frame. `scene.camera` is put back before it returns.
pub(crate) fn shot(
    g: &Graph,
    frame: f32,
    size: (u32, u32),
    ctx: &GpuContext,
    scene: &mut Scene,
    resident: &ResidentScene,
    probe: &mut Option<GpuRealtimeSession>,
) -> Result<Shot> {
    let mut out = Shot { frame, ..Default::default() };
    for n in &g.nodes {
        let Op::Flare { flare, .. } = &n.op else { continue };
        if flare.at.is_some() {
            continue;
        }
        let l = pick(scene, &n.name, flare)?;
        let cam = scene.camera;
        let (d, dist) = towards(l, cam.pos);
        let top = l.color.x.max(l.color.y).max(l.color.z).max(1e-6);
        let color = [l.color.x / top, l.color.y / top, l.color.z / top];
        let at = project(&cam, d, size.0 as f32 / size.1 as f32);
        let mut light = FlareLight { at: at.unwrap_or([0.5; 2]), seen: at.map_or(0.0, in_frame), color };
        if light.seen > 0.0 {
            scene.camera = Camera {
                target: Vec3::new(cam.pos.x + d.x, cam.pos.y + d.y, cam.pos.z + d.z),
                fov_y_deg: PROBE_FOV,
                shift_x: 0.0,
                shift_y: 0.0,
                f_stop: 0.0,
                ..cam
            };
            let free = open_sky(ctx, scene, resident, probe, dist);
            scene.camera = cam;
            light.seen *= free?;
        }
        out.flares.push((n.name.clone(), light));
    }
    Ok(out)
}

/// The share of a small view from `scene.camera` with nothing nearer than `dist`.
fn open_sky(
    ctx: &GpuContext,
    scene: &Scene,
    resident: &ResidentScene,
    probe: &mut Option<GpuRealtimeSession>,
    dist: f32,
) -> Result<f32> {
    if probe.is_none() {
        *probe = Some(GpuRealtimeSession::new(ctx, PROBE, PROBE, 0).map_err(gpu_err)?);
    }
    let rt = probe.as_mut().ok_or_else(|| gpu_err("flare probe"))?;
    rt.set_kiln_samples(1);
    rt.set_kiln_passes(true);
    let cfg = RenderConfig { width: PROBE, height: PROBE, bloom_strength: 0.0, ..RenderConfig::default() };
    render_realtime_step_gpu(ctx, resident.gpu(), scene, &cfg, rt).map_err(gpu_err)?;
    let (_, _, px) = rt.take_kiln_passes().ok_or_else(|| gpu_err("flare probe: no passes"))?;
    let free = px.iter().filter(|p| p[3] > dist.min(1e9) * 0.99).count();
    Ok(free as f32 / px.len().max(1) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_land_where_the_camera_sees_them() {
        let c = Camera {
            pos: Vec3::new(0.0, 0.0, 0.0),
            target: Vec3::new(0.0, 1.0, 0.0),
            up: Vec3::new(0.0, 0.0, 1.0),
            fov_y_deg: 90.0,
            shift_x: 0.0,
            shift_y: 0.0,
            projection: CameraProjection::Perspective,
            ..Camera::default()
        };
        let near = |a: Option<[f32; 2]>, b: [f32; 2]| {
            let a = a.unwrap();
            assert!((a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5, "{a:?} {b:?}");
        };
        near(project(&c, Vec3::new(0.0, 1.0, 0.0), 2.0), [0.5, 0.5]);
        near(project(&c, unit(Vec3::new(0.0, 1.0, 1.0)), 2.0), [0.5, 1.0]);
        near(project(&c, unit(Vec3::new(2.0, 1.0, 0.0)), 2.0), [1.0, 0.5]);
        assert_eq!(project(&c, Vec3::new(0.0, -1.0, 0.0), 2.0), None);
        assert_eq!(in_frame([0.5, 0.9]), 1.0);
        assert_eq!(in_frame([0.5, 1.2]), 0.0);
    }
}

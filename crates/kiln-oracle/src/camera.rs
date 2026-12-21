//! The active camera at a frame: projection to normalised frame coordinates and primary rays.
use crate::bvh::V3;
use crate::geo::{inverse, xdir, xform, Anim};
use kiln_ir::math::Mat4;
use kiln_ir::*;
use std::collections::HashMap;

/// A camera ready to project: Blender conventions (looks down local -Z, +Y up, sensor fit).
#[derive(Clone, Debug)]
pub struct CamView {
    pub id: Id,
    pub name: String,
    pub m: Mat4,
    pub inv: Mat4,
    pub ortho: bool,
    /// Half frame extent: tangent at depth 1 (perspective) or metres (orthographic).
    pub half: [f64; 2],
    pub clip: [f32; 2],
    /// Output resolution (render res x pct).
    pub res: [u32; 2],
    pub lens: f32,
    /// Focus distance (m) when depth of field is on.
    pub focus: Option<f32>,
}

impl CamView {
    /// The active camera at `frame` (`None` when the scene has no camera).
    ///
    /// ```
    /// let s = kiln_lang::parse("kiln 1\nscene s\ncam C lens=50 pos=0,-5,0 rot=90,0,0\n").unwrap();
    /// let a = kiln_oracle::Anim::default();
    /// let c = kiln_oracle::CamView::active(&s, &a, &a.pose(&s, 0.0), 0).unwrap();
    /// let (u, v, d) = c.project([0.0, 0.0, 0.0]).unwrap();
    /// assert!((u - 0.5).abs() < 1e-5 && (v - 0.5).abs() < 1e-5 && (d - 5.0).abs() < 1e-5);
    /// ```
    pub fn active(
        s: &Scene,
        anim: &Anim,
        world: &HashMap<Id, Mat4>,
        frame: i32,
    ) -> Option<CamView> {
        let id = s.active_camera(frame)?;
        let o = s.object(id)?;
        let ObjKind::Camera(c) = &o.kind else {
            return None;
        };
        let f = frame as f32;
        let lens = anim.value(id, Prop::Lens, f).unwrap_or(c.lens).max(1e-3);
        let res = [
            (s.render.res[0] * s.render.pct / 100).max(1),
            (s.render.res[1] * s.render.pct / 100).max(1),
        ];
        let aspect = res[0] as f64 / res[1] as f64;
        let horizontal = kiln_io::conv::fits_width(c.fit, aspect as f32);
        let ortho = c.proj == Proj::Ortho;
        let big = if ortho {
            c.ortho_scale as f64 * 0.5
        } else {
            // Blender `BKE_camera_sensor_size`: `sensor_y` for a Vertical fit, `sensor_x` otherwise.
            let sensor = if c.fit == SensorFit::Vertical { c.sensor_height } else { c.sensor };
            sensor as f64 * 0.5 / lens as f64
        };
        let half = if horizontal {
            [big, big / aspect]
        } else {
            [big * aspect, big]
        };
        let m = world.get(&id).copied().unwrap_or(kiln_ir::math::IDENTITY);
        let focus = c.dof.as_ref().map(|d| {
            anim.value(id, Prop::Focus, f).unwrap_or(match d.focus_obj {
                Some(t) => world
                    .get(&t)
                    .map(|tm| {
                        let p = [tm[0][3] - m[0][3], tm[1][3] - m[1][3], tm[2][3] - m[2][3]];
                        (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt() as f32
                    })
                    .unwrap_or(d.focus),
                None => d.focus,
            })
        });
        Some(CamView {
            id,
            name: o.name.clone(),
            inv: inverse(&m),
            m,
            ortho,
            half,
            clip: c.clip,
            res,
            lens,
            focus,
        })
    }

    /// Camera position (world).
    pub fn pos(&self) -> V3 {
        [
            self.m[0][3] as f32,
            self.m[1][3] as f32,
            self.m[2][3] as f32,
        ]
    }

    /// World point -> `(u, v, depth)`: `u` 0..1 left to right, `v` 0..1 top to bottom; `None`
    /// behind the camera.
    pub fn project(&self, p: V3) -> Option<(f64, f64, f64)> {
        let c = xform(&self.inv, p);
        let d = -(c[2] as f64);
        if d <= 1e-6 {
            return None;
        }
        let (x, y) = if self.ortho {
            (c[0] as f64 / self.half[0], c[1] as f64 / self.half[1])
        } else {
            (
                c[0] as f64 / d / self.half[0],
                c[1] as f64 / d / self.half[1],
            )
        };
        Some(((x + 1.0) * 0.5, (1.0 - y) * 0.5, d))
    }

    /// Primary ray through `(u, v)`: origin and (non-unit) direction, world space.
    pub fn ray(&self, u: f64, v: f64) -> (V3, V3) {
        let x = (u * 2.0 - 1.0) * self.half[0];
        let y = (1.0 - v * 2.0) * self.half[1];
        if self.ortho {
            (
                xform(&self.m, [x as f32, y as f32, 0.0]),
                xdir(&self.m, [0.0, 0.0, -1.0]),
            )
        } else {
            (self.pos(), xdir(&self.m, [x as f32, y as f32, -1.0]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Vertical fit spans the frame height with `sensor_height` (Blender `BKE_camera_sensor_size`), as kiln-io's
    /// export and the renderers frame it; the oracle used the 36 mm width (a 9:16 short framed 1.5x too wide).
    #[test]
    fn vertical_fit_uses_sensor_height() {
        let src = "kiln 1\nscene s\nrender res=540x960\ncam C lens=24 sensor_height=24 fit=vertical pos=0,-5,0 rot=90,0,0\n";
        let s = kiln_lang::parse(src).unwrap();
        let a = crate::Anim::default();
        let c = CamView::active(&s, &a, &a.pose(&s, 0.0), 0).unwrap();
        assert!((c.half[1] - 0.5).abs() < 1e-9, "half height {:?}", c.half);
        assert!((c.half[0] - 0.5 * 540.0 / 960.0).abs() < 1e-9, "half width {:?}", c.half);
    }
}

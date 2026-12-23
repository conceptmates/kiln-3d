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
    /// Frame moved sideways and up, in parts of its width and height.
    pub shift: [f64; 2],
    /// A panorama and its sensor (mm): depths are distances then.
    pub pano: Option<(kiln_ir::camera::Pano, [f32; 2])>,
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
        let s2 = c.shift.map(f64::from);
        let shift = if c.pano.is_some() {
            s2
        } else if horizontal {
            [s2[0], s2[1] * aspect]
        } else {
            [s2[0] / aspect, s2[1]]
        };
        let mm = if c.fit == SensorFit::Vertical { c.sensor_height } else { c.sensor };
        let a = aspect as f32;
        let pano = c.pano.map(|p| (p, if horizontal { [mm, mm / a] } else { [mm * a, mm] }));
        let m = world.get(&id).copied().unwrap_or(kiln_ir::math::IDENTITY);
        let left = c.works_out().and_then(|_| anim.value(id, Prop::Focus, f));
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
        let focus = left.or(focus);
        Some(CamView {
            id,
            name: o.name.clone(),
            inv: inverse(&m),
            m,
            ortho,
            half,
            shift,
            pano,
            clip: [c.near(s.render.mode), c.clip[1]],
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
        if let Some((p, mm)) = &self.pano {
            let c = c.map(f64::from);
            let [u, v] = p.point(c, *mm)?;
            return Some((u - self.shift[0], 1.0 - v + self.shift[1], (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt()));
        }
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
        Some(((x + 1.0) * 0.5 - self.shift[0], (1.0 - y) * 0.5 + self.shift[1], d))
    }

    /// Primary ray through `(u, v)`: origin and (non-unit) direction, world space.
    pub fn ray(&self, u: f64, v: f64) -> (V3, V3) {
        let (u, v) = (u + self.shift[0], v - self.shift[1]);
        if let Some((p, mm)) = &self.pano {
            // no direction where the lens shows nothing
            let d = p.ray(u, 1.0 - v, *mm).unwrap_or_default();
            return (self.pos(), xdir(&self.m, d.map(|x| x as f32)));
        }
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

    /// [`CamView::ray`] from the near plane: what `clip=` cuts away hides nothing.
    pub fn ray_in(&self, u: f64, v: f64) -> (V3, V3) {
        let (o, d) = self.ray(u, v);
        (std::array::from_fn(|i| o[i] + self.clip[0] * d[i]), d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_undoes_ray() {
        for cam in [
            "lens=50 shift=0.2,-0.1",
            "lens=50 fit=vertical shift=0.2,-0.1",
            "ortho=4 shift=0.2,-0.1",
            "pano=equirect",
            "pano=fisheye fov=170",
            "pano=equisolid lens=8",
            "pano=poly",
            "pano=mirror",
            "pano=cylinder",
            "pano=face shift=0.1,0",
        ] {
            let s = kiln_lang::parse(&format!("kiln 1\nscene s\nrender res=640x360\ncam C {cam} pos=1,-5,2 rot=70,10,20\n")).unwrap();
            let a = Anim::default();
            let c = CamView::active(&s, &a, &a.pose(&s, 0.0), 0).unwrap();
            for (u, v) in [(0.5, 0.5), (0.4, 0.7), (0.55, 0.3)] {
                let (o, d) = c.ray(u, v);
                let p = std::array::from_fn(|i| o[i] + 3.0 * d[i]);
                let q = c.project(p).unwrap_or_else(|| panic!("{cam}"));
                assert!((q.0 - u).abs() + (q.1 - v).abs() < 1e-4, "{cam} {u},{v}: {q:?}");
            }
        }
    }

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

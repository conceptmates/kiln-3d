//! What keys do to lights and to visibility: glTF has channels for neither, so they come from the scene itself.
use crate::source::{FrameDeltas, LightState};
use jolteon_ir::{Light, LightKind, Mat4, Scene, Vec3};
use kiln_io::extras::sample_at;
use kiln_ir::{Id, Interp, Track};

/// An area light on a glTF node: how it lies in the node's axes.
pub(crate) struct AreaNode {
    pub(crate) light: u32,
    pub(crate) node: usize,
    dir: Vec3,
    up: Vec3,
    /// Size in the node's units: its scale stretches the light.
    kind: LightKind,
}

/// `v` along the axes of `m`, each of length 1.
fn into(m: &Mat4, v: Vec3) -> Vec3 {
    let a = |x| v.dot(m.transform_vector(x).normalize());
    Vec3::new(a(Vec3::X), a(Vec3::Y), a(Vec3::Z))
}

fn out_of(m: &Mat4, v: Vec3) -> Vec3 {
    let a = |x, k: f32| m.transform_vector(x).normalize() * k;
    (a(Vec3::X, v.x) + a(Vec3::Y, v.y) + a(Vec3::Z, v.z)).normalize()
}

/// `kind` with its two sides multiplied.
fn stretched(kind: LightKind, [x, y]: [f32; 2]) -> LightKind {
    match kind {
        LightKind::AreaRect { size_x, size_y, spread_rad } => {
            LightKind::AreaRect { size_x: size_x * x, size_y: size_y * y, spread_rad }
        }
        LightKind::AreaDisk { radius, spread_rad } => LightKind::AreaDisk { radius: radius * x, spread_rad },
        k => k,
    }
}

impl AreaNode {
    /// `rest`: the node's matrix (Z-up) while `l` is as it was loaded.
    pub(crate) fn new(light: u32, node: usize, l: &Light, rest: &Mat4) -> AreaNode {
        let mut n = AreaNode { light, node, dir: into(rest, l.dir), up: into(rest, l.up), kind: l.kind };
        n.kind = stretched(l.kind, n.scale(rest).map(|s| 1.0 / s));
        n
    }

    /// How long the light's sides become under `m`.
    fn scale(&self, m: &Mat4) -> [f32; 2] {
        [self.dir.cross(self.up), self.up].map(|v| m.transform_vector(v).len().max(1e-6))
    }

    pub(crate) fn at(&self, l: &Light, m: &Mat4) -> LightState {
        LightState {
            pos: m.transform_point(Vec3::ZERO),
            dir: out_of(m, self.dir),
            up: out_of(m, self.up),
            kind: stretched(self.kind, self.scale(m)),
            ..LightState::of(l)
        }
    }
}

struct Lamp {
    index: u32,
    light: kiln_ir::Light,
    keys: Vec<Track>,
}

struct Shown {
    objects: Vec<u32>,
    light: Option<u32>,
    key: Track,
}

/// The keyed lights of a scene, and what appears and disappears.
#[derive(Default)]
pub(crate) struct Lamps {
    lamps: Vec<Lamp>,
    shown: Vec<Shown>,
}

impl Lamps {
    /// `lights`, `shown`: see [`kiln_io::export::Exported`]; `of`: the object's name and what it became.
    pub(crate) fn new(
        scene: &Scene,
        lights: Vec<(kiln_ir::Light, String, Vec<Track>)>,
        shown: Vec<Track>,
        of: impl Fn(Id) -> (String, Vec<u32>),
    ) -> Lamps {
        let find = |name: &str| scene.lights.iter().position(|l| l.name == name).map(|i| i as u32);
        let lamps = lights.into_iter().filter_map(|(light, name, keys)| Some(Lamp { index: find(&name)?, light, keys }));
        let shown = shown.into_iter().filter_map(|key| {
            let (name, objects) = of(key.target);
            let light = find(&name).filter(|_| objects.is_empty());
            (light.is_some() || !objects.is_empty()).then_some(Shown { objects, light, key })
        });
        Lamps { lamps: lamps.collect(), shown: shown.collect() }
    }

    /// Everything keyed as it is at frame `at` of a shutter around frame `mid`.
    pub(crate) fn sample(&self, scene: &Scene, [mid, at]: [f32; 2], fps: f32, out: &mut FrameDeltas) {
        // held keys change on a frame, not within a shutter
        let value = |t: &Track| sample_at(t, if t.interp == Interp::Step { mid } else { at }, fps);
        for lamp in &self.lamps {
            let mut l = lamp.light.clone();
            for t in &lamp.keys {
                l.set(t.prop, &value(t));
            }
            let Some(rest) = scene.lights.get(lamp.index as usize) else { continue };
            let s = state(out, lamp.index, rest);
            s.color = Vec3::from_array(l.rgb());
            let sun = l.kind == kiln_ir::LightKind::Sun;
            s.power = if sun { kiln_io::sun_w_m2(l.power) as f32 } else { l.power };
            s.kind = match s.kind {
                LightKind::Point { .. } => LightKind::Point { radius: l.radius.max(0.0) },
                LightKind::Spot { .. } => {
                    LightKind::Spot { radius: l.radius.max(0.0), outer_angle_rad: l.cone, blend: l.blend }
                }
                LightKind::Sun { .. } => LightKind::Sun { angular_diameter_rad: l.angle },
                k => {
                    let part = |i: usize| l.size[i].max(1e-4) / lamp.light.size[i].max(1e-4);
                    let square = matches!(l.shape, kiln_ir::AreaShape::Square | kiln_ir::AreaShape::Disk);
                    stretched(k, [part(0), part(usize::from(!square))])
                }
            };
        }
        for s in &self.shown {
            let on = sample_at(&s.key, mid, fps).first().is_none_or(|v| *v >= 0.5);
            out.visibility.extend(s.objects.iter().map(|&o| (o, on)));
            if let Some((i, rest)) = s.light.and_then(|i| Some((i, scene.lights.get(i as usize)?))) {
                let l = state(out, i, rest);
                if !on {
                    l.power = 0.0;
                }
            }
        }
    }
}

/// The entry of light `i`, made from how it was loaded if nothing else moves it.
fn state<'a>(out: &'a mut FrameDeltas, i: u32, rest: &Light) -> &'a mut LightState {
    let k = out.lights.iter().position(|(j, _)| *j == i).unwrap_or_else(|| {
        out.lights.push((i, LightState::of(rest)));
        out.lights.len() - 1
    });
    &mut out.lights[k].1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Assets, IrOptions, IrSource, SceneSource};

    fn at(src: &mut IrSource, frame: f64) -> FrameDeltas {
        let mut d = FrameDeltas::default();
        src.sample(src.snapshot().timeline.time_of(frame as i64), &mut d);
        d
    }

    #[test]
    fn keys_reach_every_kind_of_light() {
        let text = "kiln 1\nscene t\ntimeline fps=10 frames=0..10\ncam C pos=0,-5,2 rot=70,0,0\nmesh M cube size=1\nobj Box mesh=M\n\
            light Bulb point power=100 radius=0.1 temp=3000 pos=0,0,3\nlight Beam spot power=100 cone=40 pos=0,0,4\n\
            light Panel area power=50 size=1,2 shape=rectangle pos=0,0,3 scale=2,1,1\nlight Sun sun strength=2 angle=1\n\
            clip c\ntrack c Bulb.power linear 0:100 10:300\ntrack c Bulb.color linear 0:1,1,1 10:0,1,1\n\
            track c Bulb.radius linear 0:0.1 10:0.3\ntrack c Beam.cone linear 0:40 10:60\n\
            track c Panel.size linear 0:1,2 10:2,4\ntrack c Panel.rot linear 0:0,0,0 10:90,0,0\n\
            track c Sun.strength linear 0:2 10:4\ntrack c Sun.angle step 0:1 10:3\ntrack c Box.vis step 0:1 5:0\n";
        let s = kiln_lang::parse(text).unwrap();
        // what is printed reads the same
        assert_eq!(kiln_lang::parse(&kiln_lang::print(&s)).unwrap(), s);
        let mut src = IrSource::new(&s, &mut Assets::new("."), &IrOptions::default()).unwrap();
        let rest = src.snapshot().scene.lights.clone();
        let get = |d: &FrameDeltas, n: &str| {
            let i = rest.iter().position(|l| l.name == n).unwrap() as u32;
            d.lights.iter().find(|l| l.0 == i).unwrap().1
        };
        let (a, b, c) = (at(&mut src, 0.0), at(&mut src, 5.0), at(&mut src, 10.0));
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-3 * b.abs().max(1.0), "{a} for {b}");
        for l in &rest {
            // the first key is the light's own value: nothing jumps
            let s = get(&a, &l.name);
            near(s.power, l.power);
            assert!((s.color - l.color).len() < 1e-4 && (s.dir - l.dir).len() < 1e-4, "{s:?} for {l:?}");
            let (k, r) = (format!("{:.3?}", s.kind), format!("{:.3?}", l.kind));
            assert_eq!(k, r);
        }
        near(get(&b, "Bulb").power, 200.0);
        near(get(&c, "Bulb").color.x, 0.0);
        near(get(&c, "Bulb").color.y, rest.iter().find(|l| l.name == "Bulb").unwrap().color.y);
        assert!(matches!(get(&c, "Bulb").kind, LightKind::Point { radius } if (radius - 0.3).abs() < 1e-5));
        assert!(matches!(get(&c, "Beam").kind, LightKind::Spot { outer_angle_rad, .. } if (outer_angle_rad.to_degrees() - 60.0).abs() < 1e-3));
        assert!(matches!(get(&c, "Panel").kind, LightKind::AreaRect { size_x, size_y, .. } if (size_x - 4.0).abs() < 1e-3 && (size_y - 4.0).abs() < 1e-3));
        near(get(&c, "Panel").dir.y, 1.0);
        near(get(&c, "Sun").power, 4.0);
        assert!(matches!(get(&b, "Sun").kind, LightKind::Sun { angular_diameter_rad } if (angular_diameter_rad.to_degrees() - 1.0).abs() < 1e-3));
        assert_eq!([&a, &b].map(|d| d.visibility[0].1), [true, false]);
        assert!(src.snapshot().warnings.is_empty(), "{:?}", src.snapshot().warnings);
    }
}

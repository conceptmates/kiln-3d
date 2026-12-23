//! What reaches the ground of the light of a sun of the sky: its own strength (`light Sun sun sky=true`) and the share that the
//! clouds (`world clouds=`) leave at a place. For the numbers in answers; the renderers work it out for each pixel.

use crate::{clouds::Layer, sky};
use kiln_ir::{math::Mat4, Clouds, Light, LightKind, ObjKind, Scene};

/// The lamp `l`, standing at `at`, as the renderers get it: a sun of the sky with its colour and strength; `None` for others.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nworld sky=true\nlight Sun sun strength=0.5 sky=true\n").unwrap();
/// let kiln_ir::ObjKind::Light(l) = &s.objects[0].kind else { panic!() };
/// let real = kiln_io::daylight::shines(&s, l, &kiln_ir::math::IDENTITY).unwrap();
/// assert!((1.4..1.8).contains(&(real.power / kiln_ir::LUX_PER_W_M2)) && real.color[2] < 0.8);
/// ```
pub fn shines(s: &Scene, l: &Light, at: &Mat4) -> Option<Light> {
    let air = s.world.sky.filter(|_| l.sky)?;
    let (color, power) = sky::sunlight(&air, [at[0][2], at[1][2], at[2][2]]);
    Some(Light { color, power: l.power * power, temp: None, ..l.clone() })
}

/// The light (luminance, W/m2) that the clear sky of `s` gives flat ground at `world strength=1`; `None` without `sky=true`.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nworld sky=true\nlight Sun sun rot=60,0,0 sky=true\n").unwrap();
/// assert_eq!(kiln_io::daylight::ground(&s), Some(0.25));
/// ```
pub fn ground(s: &Scene) -> Option<f64> {
    s.world.sky?;
    let at = s.world_matrices();
    let suns = || s.objects.iter().filter_map(|o| if let ObjKind::Light(l) = &o.kind { Some((o.id, l)) } else { None }).filter(|(_, l)| l.kind == LightKind::Sun);
    let sun = suns().find(|(_, l)| l.sky).or(suns().next());
    // without a sun the sky takes one that stands 35 degrees high
    let up = sun.and_then(|(id, _)| at.get(&id)).map_or(35.0, |m| m[2][2].atan2(m[0][2].hypot(m[1][2])).to_degrees());
    Some(sky::wanted(up))
}

/// The share of the sun's direct light, 0 to 1, that the clouds `c` leave at places on the ground, each with its weight, for a
/// sun in the direction `to_sun` (of length 1); at the first frame, before the wind moves them. The same shadow as on the picture
/// (`kiln_cloud_shade` in the shader).
///
/// ```
/// use kiln_io::daylight::left;
/// let c = |cover| kiln_ir::Clouds { cover, ..Default::default() };
/// let noon = [0.0, 0.0, 1.0];
/// // a row of places over 24 km
/// let row: Vec<_> = (0..25).map(|i| ([1000.0 * i as f32, 0.0, 0.0], 1.0)).collect();
/// let [clear, half, closed] = [0.0, 0.5, 1.0].map(|cover| left(&c(cover), noon, &row));
/// assert!(clear == 1.0 && half < 0.9 && closed < 0.5 * half, "{half} {closed}");
/// ```
pub fn left(c: &Clouds, to_sun: [f32; 3], at: &[([f32; 3], f32)]) -> f32 {
    let all: f32 = at.iter().map(|p| p.1).sum();
    if c.cover <= 0.0 || to_sun[2] <= 0.0 || all <= 0.0 {
        return 1.0;
    }
    let l = Layer::new(c.cover, c.height, c.seed, to_sun);
    let one = |p: [f32; 3]| {
        if p[2] >= l.base + l.thick {
            return 1.0;
        }
        let far = (l.base - p[2]).max(0.0) / to_sun[2].max(0.1);
        let depth = l.at([p[0] + far * to_sun[0], p[1] + far * to_sun[1]], ((p[2] - l.base) / l.thick).clamp(0.0, 1.0))[1];
        0.7 * (-depth).exp() + 0.3 * (-0.3 * depth).exp()
    };
    at.iter().map(|p| p.1 * one(p.0)).sum::<f32>() / all
}

//! `world sky=true`: a clear sky for the place of the sun, as a picture every renderer reads (fast, pt, Blender), and
//! the colour and strength of the sunlight that comes through the same air (`light ... sky=true`).
//!
//! The air is that of Blender's Sky Texture (`air.rs`). The brightness is not: a real sky loses nine tenths of its light between
//! noon and sunset and a thousandth is left at the end of dusk, which no picture shows without another exposure. So sky and
//! sunlight are scaled together by the sun's height (`Sphere::scale`), and a picture stays readable from noon to blue hour.

use crate::{air, clouds, glb::Assets, Error};
use clouds::Layer;
use kiln_ir::{Clouds, Id, LightKind, ObjKind, Scene, Sky};
use std::borrow::Cow;

type C = [f64; 3];

/// How high the eye stands, km.
const EYE: f64 = 0.1;
/// The brightest a sky gets: renderers take what is over 10 in a picture for a sun and make a second lamp of it.
const CAP: f64 = 9.5;
/// Where the sun stands in a scene without one: 35 degrees high.
const NO_SUN: C = [-0.579, -0.579, 0.574];

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn luminance(c: C) -> f64 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The light (luminance, W/m2) that a clear sky gives flat ground with the sun `height` degrees high: the same by day and at
/// sunset, then less. The sun on a face turned to it then has a `strength` of 3 at noon, 3.5 at 20 degrees and 2 at 3 degrees.
pub(crate) fn wanted(height: f64) -> f64 {
    let part = |a: f64, b: f64, from: f64, to: f64| from * (to / from).powf(((a - height) / (a - b)).clamp(0.0, 1.0));
    if height > -9.0 { part(-5.0, -9.0, 0.25, 0.15) } else { part(-9.0, -12.0, 0.15, 0.08) }
}

/// The air with the sun at one height.
struct Sphere {
    air: air::Air,
    /// The sun's height, radians.
    high: f64,
    /// From the numbers of the real sky to those of a scene.
    scale: f64,
}

impl Sphere {
    fn new(sky: Sky, to_sun: C) -> Self {
        let high = to_sun[2].clamp(-1.0, 1.0).asin();
        let earth = air::Air::new(Sky::default());
        // by the clear sky of the Earth, so that haze still takes light from the sun and gives it to the sky; as it is after the
        // last light of dusk
        let dusk = high.max(-12f64.to_radians());
        let scale = wanted(dusk.to_degrees()) / luminance(air::rgb(earth.flat(dusk, 24)));
        let same = (sky.air, sky.dust, sky.ozone) == (1.0, 1.0, 1.0);
        Self { air: if same { earth } else { air::Air::new(sky) }, high, scale }
    }

    fn color(&self, x: air::S4) -> C {
        air::rgb(x).map(|x| x.max(0.0) * self.scale)
    }

    /// The sun's light `h` km above the ground.
    fn sun(&self, h: f64) -> C {
        self.color(self.air.sun(h, self.high.sin()))
    }

    /// What `strength` a lamp has that is as strong as this sun above the air.
    fn above(&self) -> f64 {
        luminance(self.color(air::SUN))
    }

    fn table(t: &[C], w: usize, h: usize, u: f64, v: f64) -> C {
        let (x, y) = (u.clamp(0.0, 1.0) * (w - 1) as f64, v.clamp(0.0, 1.0) * (h - 1) as f64);
        let (i, j) = ((x as usize).min(w - 2), (y as usize).min(h - 2));
        let (fx, fy) = (x - i as f64, y - j as f64);
        let at = |i: usize, j: usize| t[j * w + i];
        std::array::from_fn(|c| mix(mix(at(i, j)[c], at(i + 1, j)[c], fx), mix(at(i, j + 1)[c], at(i + 1, j + 1)[c], fx), fy))
    }

    /// The clear sky seen from the ground by the angle from the sun's side (`AROUND`, first) and height (`UP`), with more
    /// room near the sun and the horizon.
    fn table_of_sky(&self) -> Vec<C> {
        use std::f64::consts::{FRAC_PI_2, PI};
        // what lies under the horizon is lit by both
        let (sun, sky) = (self.air.sun(EYE, self.high.sin()), self.air.flat(self.high, 24));
        let ground = std::array::from_fn(|k| sun[k] * self.high.sin().max(0.0) + sky[k]);
        clouds::each(AROUND * UP, AROUND, |k| {
            let v = 2.0 * ((k / AROUND) as f64 + 0.5) / UP as f64 - 1.0;
            let around = PI * ((k % AROUND) as f64 / (AROUND - 1) as f64).powi(2);
            let c = self.color(self.air.sky(self.high, v.signum() * v * v * FRAC_PI_2, around, ground));
            let most = c.iter().copied().fold(CAP, f64::max);
            c.map(|x| x * CAP / most)
        })
    }

    /// That sky at the angle `up` over the horizon and `around` from the side of the sun.
    fn seen(table: &[C], up: f64, around: f64) -> C {
        use std::f64::consts::{FRAC_PI_2, PI};
        let v = up.signum() * (up.abs() / FRAC_PI_2).sqrt();
        let v = ((v + 1.0) * 0.5 * UP as f64 - 0.5) / (UP - 1) as f64;
        Self::table(table, AROUND, UP, (around / PI).sqrt(), v)
    }

    /// The sky as an equirectangular picture, linear colours, rows from the zenith down.
    fn picture(&self, to_sun: C, w: usize, h: usize, view: Option<&View>) -> Vec<[f32; 3]> {
        use std::f64::consts::{PI, TAU};
        let table = self.table_of_sky();
        let sun_at = to_sun[1].atan2(to_sun[0]);
        clouds::each(w * h, w, |i| {
            let up = (0.5 - ((i / w) as f64 + 0.5) / h as f64) * PI;
            let phi = PI - ((i % w) as f64 + 0.5) / w as f64 * TAU;
            let around = ((phi - sun_at + PI).rem_euclid(TAU) - PI).abs();
            let sky = Self::seen(&table, up, around).map(|c| c as f32);
            let Some(v) = view.filter(|_| up > -0.02) else { return sky };
            let dir = [up.cos() * phi.cos(), up.cos() * phi.sin(), up.sin()].map(|x| x as f32);
            let mut sum = [0.0f32; 3];
            for k in 0..2 {
                let (c, left) = clouds::march(&v.layer, &v.lit, [0.0, 0.0, 2.0], dir, f32::MAX, sky, 64, 0.25 + 0.5 * k as f32);
                (0..3).for_each(|a| sum[a] += 0.5 * (c[a] + left * sky[a]));
            }
            sum
        })
    }

    /// The light in clouds `c` for a sun of this `power` and a sky of `strength`.
    fn light(&self, c: &Clouds, to_sun: C, power: Power, strength: f64) -> clouds::Lit {
        let power = match power {
            Power::Times(x) => x,
            Power::Lamp(x) => x / self.above(),
        };
        let km = f64::from(c.height) / 1000.0;
        let sun = self.sun(1.25 * km).map(|x| x * power);
        // the mean of the upper half of the sky, by the area each row stands for
        let table = self.table_of_sky();
        let (mut sky, mut all) = ([0.0; 3], 0.0);
        for i in 0..400 {
            let up = ((f64::from(i / 20) + 0.5) / 20.0).asin();
            let c = Self::seen(&table, up, (f64::from(i % 20) + 0.5) / 20.0 * std::f64::consts::PI);
            (0..3).for_each(|a| sky[a] += c[a] * strength);
            all += 1.0;
        }
        let sky = sky.map(|x| x / all);
        let open = 1.0 - 0.7 * f64::from(c.cover);
        let ground = std::array::from_fn::<f64, 3, _>(|a| 0.2 * (open * sun[a] * to_sun[2].max(0.0) / std::f64::consts::PI + sky[a]));
        let air = self.air.loss(0.4 * km).map(|x| (x / 1000.0) as f32);
        clouds::Lit {
            to_sun: to_sun.map(|x| x as f32),
            sun: sun.map(|x| x as f32),
            above: sky.map(|x| (0.8 * x) as f32),
            below: ground.map(|x| (0.8 * x) as f32),
            air,
        }
    }
}

/// Size of the table of the clear sky.
pub const AROUND: usize = 97;
pub const UP: usize = 256;

/// Clouds and the light in them.
struct View {
    layer: Layer,
    lit: clouds::Lit,
}

/// The clouds of a scene for a renderer that draws them itself.
pub struct Overhead {
    pub layer: Layer,
    pub lit: clouds::Lit,
    pub wind: [f32; 2],
    /// The clear sky behind them, `AROUND * UP`: by the angle from the sun's side, `around = pi * (i / (AROUND - 1))^2`, and
    /// by height, `v * |v| * pi / 2` with `v = 2 * (j + 0.5) / UP - 1`.
    pub clear: Vec<[f32; 3]>,
}

/// The suns of `s` with the direction to each, and which of them takes its light from the sky.
fn suns(s: &Scene) -> Vec<(Id, C, bool)> {
    let at = s.world_matrices();
    s.objects
        .iter()
        .filter_map(|o| match &o.kind {
            ObjKind::Light(l) if l.kind == LightKind::Sun => {
                let m = at.get(&o.id)?;
                let z = [m[0][2], m[1][2], m[2][2]].map(f64::from);
                let len = z.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
                Some((o.id, z.map(|x| x / len), l.sky))
            }
            _ => None,
        })
        .collect()
}

/// How strong a sun is: times the one of its sky, or as a lamp without the air.
#[derive(Clone, Copy, Debug)]
enum Power {
    Times(f64),
    Lamp(f64),
}

/// The sun the sky goes by, and its strength.
fn main_sun(s: &Scene, suns: &[(Id, C, bool)]) -> (C, Power) {
    let Some(x) = suns.iter().find(|x| x.2).or(suns.first()) else { return (NO_SUN, Power::Times(1.0)) };
    let power = s.objects.iter().find(|o| o.id == x.0).and_then(|o| if let ObjKind::Light(l) = &o.kind { Some(crate::sun_w_m2(l.power)) } else { None });
    (x.1, power.map_or(Power::Times(1.0), |p| if x.2 { Power::Times(p) } else { Power::Lamp(p) }))
}

/// The clouds of `s`, as they are at the first frame; `None` without `world clouds=`.
pub fn clouds(s: &Scene) -> Option<Overhead> {
    let sky = s.world.sky?;
    let c = sky.clouds.filter(|c| c.cover > 0.0)?;
    let (to_sun, power) = main_sun(s, &suns(s));
    let (sphere, strength) = (Sphere::new(sky, to_sun), f64::from(s.world.strength));
    let clear = sphere.table_of_sky().iter().map(|x| x.map(|v| (v * strength) as f32)).collect();
    let layer = Layer::new(c.cover, c.height, c.seed, to_sun.map(|x| x as f32));
    Some(Overhead { layer, lit: sphere.light(&c, to_sun, power, strength), wind: c.wind, clear })
}

/// The colour (its largest part 1) and strength of the sunlight on the ground, the sun in direction `to_sun`.
///
/// ```
/// let (noon, _) = kiln_io::sky::sunlight(&kiln_ir::Sky::default(), [0.0, 0.0, 1.0]);
/// let (late, _) = kiln_io::sky::sunlight(&kiln_ir::Sky::default(), [1.0, 0.0, 0.05]);
/// assert!(late[2] < 0.2 * noon[2]);
/// assert_eq!(kiln_io::sky::sunlight(&kiln_ir::Sky::default(), [1.0, 0.0, -0.1]).1, 0.0);
/// ```
pub fn sunlight(sky: &Sky, to_sun: C) -> ([f32; 3], f32) {
    let len = to_sun.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
    let c = Sphere::new(*sky, to_sun.map(|x| x / len)).sun(EYE);
    let most = c.iter().copied().fold(0.0, f64::max);
    (if most > 1e-9 { c.map(|x| (x / most) as f32) } else { [1.0; 3] }, most as f32)
}

/// `s` with the picture of its sky as `hdri` and with the light of the suns that take theirs from it; as it is without a
/// sky. The sky keeps the place the sun has at the start.
pub(crate) fn lit<'a>(s: Cow<'a, Scene>, assets: &Assets) -> Result<Cow<'a, Scene>, Error> {
    let Some(sky) = s.world.sky else { return Ok(s) };
    let suns = suns(&s);
    let (to_sun, power) = main_sun(&s, &suns);
    let (w, h) = (1024, 512);
    // the lamp's strength and the world's are there again when the picture is used
    let part = |p: f64| if s.world.strength > 1e-6 { p / f64::from(s.world.strength) } else { 0.0 };
    let power = match power {
        Power::Times(p) => Power::Times(part(p)),
        Power::Lamp(p) => Power::Lamp(part(p)),
    };
    let key = format!("sky-2-{sky:?}-{to_sun:.4?}{}", sky.clouds.map_or(String::new(), |_| format!("-{power:.3?}")));
    let path = crate::code::kept(&assets.base, &key, "hdr", || {
        let sphere = Sphere::new(sky, to_sun);
        let view = sky.clouds.filter(|c| c.cover > 0.0).map(|c| {
            let layer = Layer::new(c.cover, c.height, c.seed, to_sun.map(|x| x as f32));
            View { layer, lit: sphere.light(&c, to_sun, power, 1.0) }
        });
        crate::code::hdr(w, h, &sphere.picture(to_sun, w, h, view.as_ref()))
    })
    .map_err(Error::Code)?;
    let mut s = s.into_owned();
    s.world.hdri = Some(path);
    s.world.rot = [0.0; 3];
    s.world.sky = None;
    for (id, z, _) in suns.iter().filter(|x| x.2) {
        let (color, power) = sunlight(&sky, *z);
        if let Some(ObjKind::Light(l)) = s.objects.iter_mut().find(|o| o.id == *id).map(|o| &mut o.kind) {
            l.color = color;
            l.power *= power;
            l.sky = false;
        }
    }
    Ok(Cow::Owned(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mean(p: &[[f32; 3]], w: usize, rows: std::ops::Range<usize>) -> C {
        let all: Vec<_> = rows.flat_map(|y| &p[y * w..(y + 1) * w]).collect();
        std::array::from_fn(|c| all.iter().map(|x| f64::from(x[c])).sum::<f64>() / all.len() as f64)
    }

    /// Numbers of the real sky: how much light is left at the zenith, that the sky is blue high up and pale at the
    /// horizon, brightest around the sun, red when the sun is low, and dark at night.
    #[test]
    fn looks_like_the_sky_of_the_earth() {
        let at = |to_sun: C, sky: Sky| (Sphere::new(sky, to_sun), to_sun);
        let (w, h) = (256, 128);
        let picture = |to_sun: C| at(to_sun, Sky::default()).0.picture(to_sun, w, h, None);
        let noon = [0.5, 0.0, 0.75f64.sqrt()];
        let s = at(noon, Sky::default()).0;
        let day = picture(noon);
        let (zenith, low) = (mean(&day, w, 0..8), mean(&day, w, 58..63));
        // measured clear skies: 10000 to 25000 K overhead (McCamy's formula, from the sRGB primaries)
        let [x, y, z] = [[0.4124, 0.3576, 0.1805], [0.2126, 0.7152, 0.0722], [0.0193, 0.1192, 0.9505]]
            .map(|r: [f64; 3]| r.iter().zip(zenith).map(|(a, b)| a * b).sum::<f64>());
        let n = (x / (x + y + z) - 0.3320) / (0.1858 - y / (x + y + z));
        let kelvin = ((449.0 * n + 3525.0) * n + 6823.3) * n + 5520.33;
        assert!((10000.0..25000.0).contains(&kelvin) && zenith[2] > 2.0 * zenith[0], "{kelvin} K, {zenith:?}");
        assert!(low[2] < 1.8 * low[0] && low[1] > 1.5 * zenith[1], "{low:?}");
        // the sun, 60 degrees high over +x, is at u = 0.5, v = 1/6: the brightest place but for the haze at the horizon
        let most = (0..w * (h / 2 - 10)).max_by(|a, b| day[*a][1].total_cmp(&day[*b][1])).unwrap();
        assert!((most % w).abs_diff(w / 2) <= 2 && (most / w).abs_diff(h / 6) <= 2, "{} {}", most % w, most / w);
        // light of the whole sky on the ground against the sun's: a sixth to a tenth on a clear day
        let flat = |p: &[[f32; 3]]| -> f64 {
            (0..h / 2)
                .map(|y| {
                    let t = (y as f64 + 0.5) / h as f64 * std::f64::consts::PI;
                    luminance(mean(p, w, y..y + 1)) * t.sin() * t.cos() * std::f64::consts::PI / h as f64 * std::f64::consts::TAU
                })
                .sum()
        };
        let (sky, sun) = (flat(&day), luminance(s.sun(EYE)) * noon[2]);
        assert!((0.08..0.2).contains(&(sky / sun)), "{}", sky / sun);
        assert!((sky - 0.25).abs() < 0.005 && (2.5..4.0).contains(&luminance(s.sun(EYE))), "{sky} {sun}");
        // haze gives the sky what it takes from the sun
        let hazy = at(noon, Sky { dust: 4.0, ..Sky::default() }).0;
        assert!(luminance(hazy.sun(EYE)) < 0.97 * luminance(s.sun(EYE)) && flat(&hazy.picture(noon, w, h, None)) > 1.3 * sky);
        let (late, _) = sunlight(&Sky::default(), [1.0, 0.0, 0.03]);
        assert!(late[1] < 0.6 && late[2] < 0.2, "{late:?}");
        // after golden hour it only gets darker, and at night it is dark
        let mut last = f64::INFINITY;
        for i in 0..=20 {
            let up = (3.0 - f64::from(i)).to_radians();
            let to_sun = [up.cos(), 0.0, up.sin()];
            let all = flat(&picture(to_sun)) + luminance(at(to_sun, Sky::default()).0.sun(EYE)) * up.sin().max(0.0);
            assert!(all <= last * 1.002, "{i}: {all} after {last}");
            assert!(i != 15 || (all - 0.08).abs() < 0.002, "{all}");
            last = all;
        }
        let night = picture([0.8, 0.0, -0.6]);
        assert!(mean(&night, w, 0..h)[1] < 1e-3 * mean(&day, w, 0..h)[1]);
        assert!(day.iter().chain(&night).flatten().all(|x| (0.0..=9.5).contains(x)));
    }

    /// The glow of the sky stands where the lamp's light comes from, all the way round.
    #[test]
    fn the_glow_stands_behind_the_lamp() {
        for turn in [-60.0f64, 0.0, 30.0, 150.0] {
            let s = kiln_lang::parse(&format!("kiln 1\nscene t\nworld sky=true\nlight Sun sun rot=50,0,{turn} sky=true\n")).unwrap();
            let to_sun = main_sun(&s, &suns(&s)).0;
            let (x, z) = (50f64.to_radians(), turn.to_radians());
            // a lamp shines along its -Z: turned by x, then by z
            let want = [x.sin() * z.sin(), -x.sin() * z.cos(), x.cos()];
            assert!(to_sun.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{turn}: {to_sun:?}, not {want:?}");
            let (w, h) = (256, 128);
            let p = Sphere::new(Sky::default(), to_sun).picture(to_sun, w, h, None);
            let most = (0..w * (h / 2 - 10)).max_by(|a, b| p[*a][1].total_cmp(&p[*b][1])).unwrap();
            // the middle of the picture is +X, to the left it turns to +Y
            let phi = std::f64::consts::PI - ((most % w) as f64 + 0.5) / w as f64 * std::f64::consts::TAU;
            let off = phi.cos() * want[0] + phi.sin() * want[1];
            assert!(off > 0.995 * x.sin(), "{turn}: the glow is at {phi}");
        }
    }

    /// The clouds get the light the sun has up there, also from a lamp without a strength or one that is not the sky's.
    #[test]
    fn clouds_get_the_light_of_the_sun() {
        let sun = |lamp: &str| {
            let s = kiln_lang::parse(&format!("kiln 1\nscene t\nworld sky=true clouds=broken\nlight Sun sun rot=40,0,0 {lamp}\n")).unwrap();
            clouds(&s).unwrap().lit.sun[1]
        };
        let real = sun("sky=true");
        let to_sun = [0.0, -40f64.to_radians().sin(), 40f64.to_radians().cos()];
        let sphere = Sphere::new(Sky::default(), to_sun);
        assert!((0.8 * sphere.above()..sphere.above()).contains(&f64::from(real)), "{real} of {}", sphere.above());
        assert!((sun("sky=true strength=0.5") / real - 0.5).abs() < 1e-3);
        let own = sphere.above() as f32;
        assert!((sun(&format!("strength={own}")) / real - 1.0).abs() < 1e-3);
    }

    /// Clouds cover the share of the sky that was asked for, are brighter than the blue behind them where the sun shines
    /// on them, and a closed sky lets hardly any sunlight through.
    #[test]
    fn clouds_cover_what_they_should() {
        let to_sun = [0.5, 0.0, 0.75f64.sqrt()];
        let s = Sphere::new(Sky::default(), to_sun);
        let (w, h) = (192, 96);
        let clear = s.picture(to_sun, w, h, None);
        for cover in [0.25f32, 0.6, 1.0] {
            let c = Clouds { cover, ..Clouds::default() };
            let layer = Layer::new(c.cover, c.height, c.seed, to_sun.map(|x| x as f32));
            let layer_tile = layer.tile;
            let v = View { layer, lit: s.light(&c, to_sun, Power::Times(1.0), 1.0) };
            let p = s.picture(to_sun, w, h, Some(&v));
            assert!(p.iter().flatten().all(|x| x.is_finite() && *x >= 0.0));
            // from 1500 places to all sides, higher than 10 degrees: how much of the sky they hide, and that they are white
            let blue = clear[w / 2];
            let (mut hidden, mut n, mut white) = (0.0, 0, 0);
            for i in 0..1500 {
                let r = |m: f32| ((i as f32 + 0.5) * m).fract();
                let up = 0.1736 + (1.0 - 0.1736) * r(0.819_172_5);
                let ((sn, cs), flat) = ((r(0.671_043_6) * std::f32::consts::TAU).sin_cos(), (1.0 - up * up).sqrt());
                let eye = [r(0.754_877_7) * layer_tile, r(0.569_840_3) * layer_tile, 2.0];
                let (c, left) = clouds::march(&v.layer, &v.lit, eye, [flat * cs, flat * sn, up], f32::MAX, blue, 48, r(0.549_700_5));
                hidden += (1.0 - left) / 1500.0;
                if left < 0.5 {
                    n += 1;
                    white += usize::from(c[0] / c[2] > 1.3 * blue[0] / blue[2]);
                }
            }
            assert!((hidden - cover).abs() < 0.07 && white * 10 > n * 9, "{cover}: {hidden}, {white} of {n} white");
        }
        // none of it: the clear sky to the last bit
        let none = View { layer: Layer::new(0.0, 2000.0, 0, to_sun.map(|x| x as f32)), lit: s.light(&Clouds::default(), to_sun, Power::Times(1.0), 1.0) };
        assert_eq!(s.picture(to_sun, w, h, Some(&none)), clear);
    }
}

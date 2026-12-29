//! The light of a world that is more than one colour: the sun in an HDRI (where the brightest spot is and how much light
//! it brings), the picture a scene stands in, a real sky.
use crate::view::{lum, unit, Sky};
use kiln_io::glb::Assets;
use kiln_ir::Scene;
use std::f32::consts::{PI, TAU};
use std::path::Path;

/// Radiance above which a texel counts as sun (EEVEE's default world sun threshold).
const SUN: f32 = 10.0;

/// Sky of an environment image, before the world's rotation; `None` when it cannot be read.
pub fn read(path: &Path) -> Option<Sky> {
    let t = jolteon_cpu::env::load_env_image(path.to_str()?, &std::fs::read(path).ok()?).ok()?;
    let (w, h) = (t.width as usize, t.height as usize);
    (t.rgba32f.len() >= w * h * 4 && w > 0 && h > 0).then(|| of(w, h, &t.rgba32f))
}

fn of(w: usize, h: usize, px: &[f32]) -> Sky {
    let (mut mean, mut e, mut d) = (0f64, 0f64, [0f64; 3]);
    for y in 0..h {
        let th = (y as f32 + 0.5) / h as f32 * PI;
        let (st, ct) = th.sin_cos();
        let om = (st * TAU / w as f32 * PI / h as f32) as f64;
        for x in 0..w {
            let p = &px[(y * w + x) * 4..];
            let l = lum([p[0], p[1], p[2]]);
            let over = (l - SUN).max(0.0) as f64 * om;
            mean += l.min(SUN) as f64 * om;
            if over > 0.0 {
                let ph = (x as f32 + 0.5) / w as f32 * TAU;
                e += over;
                for (k, c) in [st * ph.cos(), st * ph.sin(), ct].into_iter().enumerate() {
                    d[k] += c as f64 * over;
                }
            }
        }
    }
    // spread out light (a bright window wall) has no direction worth matching
    let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let sun = (e > 0.0 && l / e > 0.8).then(|| (unit(d.map(|x| x as f32)), (e / PI as f64) as f32));
    Sky {
        mean: (mean / (4.0 * PI as f64)) as f32,
        sun,
    }
}

/// The light of the photo or 360 picture that `s` stands in, or of its real sky (`sky=true`), turned as it lies in the
/// scene; `None` without one, or when the picture cannot be read.
pub fn around(s: &Scene, assets: &Assets) -> Option<Sky> {
    let w = &s.world;
    let level = |light: f64| light as f32 / PI;
    if w.pano.is_some() {
        let g = kiln_io::pano::gives(s, assets)?;
        let sun = g.sun.map(|(d, e)| (unit(d.map(|x| x as f32)), level(e)));
        let mean = level(g.soft) / w.strength.max(1e-6);
        return Some(turned(Sky { mean, sun }, w.rot[2]));
    }
    // its sun is a lamp of the scene
    let mean = level(kiln_io::daylight::ground(s)?);
    Some(Sky { mean, sun: None })
}

/// `k` with the world turned by `rot` radians about z (the renderers look up at azimuth + rot).
pub fn turned(k: Sky, rot: f32) -> Sky {
    let (s, c) = (-rot).sin_cos();
    Sky {
        sun: k
            .sun
            .map(|(d, e)| ([c * d[0] - s * d[1], s * d[0] + c * d[1], d[2]], e)),
        ..k
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One hot texel a quarter turn round, a little above the horizon, over a grey sky.
    #[test]
    fn finds_the_sun_and_turns_it() {
        let (w, h) = (64, 32);
        let mut px = vec![0.5f32; w * h * 4];
        let i = (12 * w + 16) * 4;
        px[i..i + 3].copy_from_slice(&[4000.0, 4000.0, 4000.0]);
        let k = of(w, h, &px);
        assert!((k.mean - 0.5).abs() < 0.05, "{k:?}");
        let (d, e) = k.sun.unwrap();
        assert!(
            d[1] > 0.9 && d[2] > 0.2 && d[0].abs() < 0.1 && e > 1.0,
            "{k:?}"
        );
        let t = turned(k, PI / 2.0).sun.unwrap().0;
        assert!(t[0] > 0.9 && t[1].abs() < 0.1, "{t:?}");
        px[i..i + 3].copy_from_slice(&[0.5; 3]);
        assert_eq!(of(w, h, &px).sun, None);
    }
}

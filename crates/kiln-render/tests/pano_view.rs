//! The view read backwards for a 360 photo (`kiln_io::pano`) against the view the renderer has: a film shows the photo as it was.

use jolteon_ir::Vec3;

#[test]
fn a_photo_keeps_its_colours() {
    let show = |c: [f32; 3]| {
        let c = jolteon_cpu::agx_exact::agx(Vec3::new(c[0], c[1], c[2]), None);
        [c.x, c.y, c.z].map(|x| 255.0 * if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 })
    };
    let (mut sum, mut n, mut most) = (0.0, 0.0, 0.0f32);
    // from deep shade to a white cloud, from grey to strong colours
    for half_stops in -14i8..=5 {
        for tint in [[1.0, 1.0, 1.0], [0.6, 1.0, 1.7], [1.5, 1.0, 0.5], [0.7, 1.2, 0.4], [1.8, 0.6, 0.4], [1.0, 0.06, 0.05], [0.05, 0.6, 0.04], [0.04, 0.1, 1.2]] {
            let seen = show(tint.map(|t: f32| t * (0.5 * f32::from(half_stops)).exp2()));
            let again = show(kiln_io::pano::light_of(seen.map(|x| x / 255.0), "AgX"));
            for (a, b) in seen.iter().zip(again) {
                (sum, n, most) = (sum + (a - b).abs(), n + 1.0, most.max((a - b).abs()));
            }
        }
    }
    assert!(sum / n < 0.8 && most < 5.0, "mean {} most {most} of 255", sum / n);
}

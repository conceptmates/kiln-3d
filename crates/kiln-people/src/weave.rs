//! The surface of cloth as small pictures that repeat every 5 cm: how the light falls on stitches and threads.
use crate::noise::{cells, noise};
use std::f32::consts::TAU;
use std::path::Path;

/// Height of the cloth in metres at `u`, `v` (0..1 over 5 cm).
fn height(weave: &str, u: f32, v: f32, q: [f32; 3]) -> f32 {
    // columns of stitches: each a V, one above the other
    let stitch = |wide: f32, high: f32, deep: f32| {
        let (x, y) = (u * wide, v * high);
        let a = (x.fract() - 0.5).abs() * 2.0;
        let leg = (TAU * 0.5 * a).sin();
        let y = y + 0.9 * a;
        deep * (leg.powf(0.7) * (0.72 + 0.28 * (TAU * y).cos()))
    };
    match weave {
        "jersey" => stitch(68.0, 90.0, 1.1e-4),
        "knit" => stitch(14.0, 19.0, 8.0e-4) + stitch(70.0, 57.0, 0.6e-4),
        "rib" => 3.6e-4 * (0.5 + 0.5 * (TAU * u * 24.0).cos()).powf(0.8) + 0.3 * stitch(48.0, 90.0, 1.0e-4),
        // threads that run over three and under one, each row one farther
        "denim" | "twill" => {
            let n = if weave == "denim" { 112.0 } else { 136.0 };
            let (x, y) = (u * n, v * n);
            let (i, j) = (x.floor(), y.floor());
            let (a, b) = ((x.fract() * TAU * 0.5).sin(), (y.fract() * TAU * 0.5).sin());
            if (i + j).rem_euclid(4.0) < 1.0 { 0.6e-4 * b } else { 1.1e-4 * a * (0.75 + 0.25 * b) }
        }
        // grain: small swellings with fine valleys between them
        "leather" => {
            let c = cells(q, 26.0, 3);
            -4.5e-5 * crate::geo::smooth(0.30, 0.0, c[1] - c[0]) + 1.6e-5 * noise(q, 9.0, 4)
        }
        "rubber" => 0.8e-5 * noise(q, 60.0, 7),
        _ => 0.0,
    }
}

/// Writes the relief of a weave as a picture of directions.
pub fn save(weave: &str, to: &Path) -> Result<(), String> {
    const S: usize = 1024;
    let h: Vec<f32> = (0..S * S)
        .map(|i| {
            let (u, v) = (((i % S) as f32 + 0.5) / S as f32, 1.0 - ((i / S) as f32 + 0.5) / S as f32);
            // no thread is quite like the next; the unevenness repeats with the picture
            let (a, b) = ((TAU * u).sin_cos(), (TAU * v).sin_cos());
            let q = [a.0 + 0.3 * b.0, a.1 + 0.3 * b.1, b.0 - 0.5 * a.1];
            // threads are not much wider than a point of the picture: the mean of sixteen places
            let mean = (0..16).map(|k| height(weave, u + ((k % 4) as f32 - 1.5) / 4.0 / S as f32, v + ((k / 4) as f32 - 1.5) / 4.0 / S as f32, q)).sum::<f32>() / 16.0;
            mean * (1.0 + 0.22 * noise(q, 14.0, 5) + 0.12 * noise(q, 40.0, 6))
        })
        .collect();
    let m = 0.05 / S as f32;
    let mut px = Vec::with_capacity(S * S * 3);
    for y in 0..S {
        for x in 0..S {
            let at = |x: usize, y: usize| h[(y % S) * S + x % S];
            let u = (at(x + 1, y) - at(x + S - 1, y)) / (2.0 * m);
            let v = (at(x, y + S - 1) - at(x, y + 1)) / (2.0 * m);
            px.extend(crate::geo::unit([-u, -v, 1.0]).map(|v| ((v * 0.5 + 0.5) * 255.0 + 0.5) as u8));
        }
    }
    let mut out = vec![];
    let mut e = jpeg_encoder::Encoder::new(&mut out, 92);
    e.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
    e.encode(&px, S as u16, S as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| e.to_string())?;
    std::fs::write(to, out).map_err(|e| format!("{}: {e}", to.display()))
}

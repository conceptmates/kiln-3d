//! The path tracer's `bloom` (jolteon k54 hook) runs Blender's Glare node on kiln-comp's GPU glare instead of
//! jolteon's CPU port. kiln-comp's Bloom matches Blender's compositor (docs/COMP.md: SSIM 1.00000, max error 1.5e-3);
//! the mapping kiln-render uses must give the same image as the equivalent `comp glare` line. Since jolteon k62 its
//! CPU port (and the fast mode's GPU bloom, the same steps) is Blender's bloom too: before, its glow differed by ~26%.
//! Needs a GPU (wgpu); skips without one unless `KILN_REQUIRE_GPU=1`.

use jolteon_ir::{GlareBloom, Vec3};

/// A smooth 0.1..0.6 gradient with hot spots of 6..60 (white and coloured).
fn hdr_frame(w: u32, h: u32) -> Vec<Vec3> {
    let spots = [(60, 70, 3, Vec3::splat(60.0)), (200, 40, 5, Vec3::new(12.0, 4.0, 1.0)), (250, 140, 2, Vec3::new(1.0, 3.0, 9.0))];
    (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            for &(sx, sy, r, c) in &spots {
                if (x - sx).abs() <= r && (y - sy).abs() <= r {
                    return c;
                }
            }
            let g = 0.1 + 0.5 * x as f32 / w as f32;
            Vec3::new(g, g * 0.9, g * 0.8 + 0.05 * (y as f32 / h as f32))
        })
        .collect()
}

#[test]
fn pt_bloom_is_kiln_comps_blender_bloom() {
    let mut comp = match kiln_comp::Comp::new() {
        Ok(c) => c,
        Err(e) => {
            assert!(std::env::var("KILN_REQUIRE_GPU").as_deref() != Ok("1"), "no GPU: {e}");
            kiln_skip::skip(format!("{e}"));
            return;
        }
    };
    let (w, h) = (320u32, 180u32);
    for g in [
        // k8mg_r1's `bloom strength=0.8 size=0.6`, k8prod_r1's `bloom threshold=0.9 strength=0.3`.
        GlareBloom { threshold: 1.0, smoothness: 0.1, strength: 0.8, size: 0.6, maximum: 0.0, saturation: 1.0, tint: [1.0; 3] },
        GlareBloom { threshold: 0.9, smoothness: 0.1, strength: 0.3, size: 0.5, maximum: 0.0, saturation: 1.0, tint: [1.0; 3] },
        GlareBloom { threshold: 0.5, smoothness: 0.4, strength: 1.0, size: 0.8, maximum: 4.0, saturation: 0.5, tint: [1.0, 0.8, 0.6] },
    ] {
        let src = hdr_frame(w, h);
        let mut cpu = src.clone();
        jolteon_cpu::postfx::apply_blender_glare_bloom(&mut cpu, w as usize, h as usize, &g);
        // The mapping kiln-render's Session uses (session.rs `comp_glare`).
        let kg = kiln_comp::Glare {
            clamp: g.maximum > 0.0,
            maximum: g.maximum,
            saturation: g.saturation,
            tint: g.tint,
            ..kiln_comp::Glare::bloom(g.threshold, g.smoothness, g.strength, g.size)
        };
        let mut rgba: Vec<f32> = src.iter().flat_map(|v| [v.x, v.y, v.z, 1.0]).collect();
        comp.glare_rgba(&mut rgba, w, h, &kg).unwrap();
        // The same node written as a `comp` line (Blender's Glare node inputs).
        let line = format!(
            "comp g glare type=bloom quality=high threshold={} smooth={} clamp={} max={} strength={} sat={} tint={},{},{} size={}",
            g.threshold, g.smoothness, g.maximum > 0.0, if g.maximum > 0.0 { g.maximum } else { 10.0 }, g.strength,
            g.saturation, g.tint[0], g.tint[1], g.tint[2], g.size
        );
        let input: Vec<f32> = src.iter().flat_map(|v| [v.x, v.y, v.z, 1.0]).collect();
        let via_line = comp.run(&kiln_comp::Graph::parse(&line).unwrap(), &input, w, h).unwrap();
        let worst = rgba.iter().zip(&via_line).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-5, "{line}: mapping differs from the comp line by {worst}");
        let px: Vec<[f32; 3]> = rgba.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]]).collect();
        // How far jolteon's CPU port is from it: the glow (output - input) where the frame is not a hot spot.
        let (mut max_rel, mut sum, mut glow_sum, mut n) = (0.0f32, 0.0f64, 0.0f64, 0usize);
        let arr = |v: &Vec3| [v.x, v.y, v.z];
        for ((s, c), k) in src.iter().map(arr).zip(cpu.iter().map(arr)).zip(&px) {
            if s.iter().any(|&v| v > 1.0) {
                continue;
            }
            for ch in 0..3 {
                let (gc, gk) = (c[ch] - s[ch], k[ch] - s[ch]);
                max_rel = max_rel.max((gk - gc).abs() / (0.05 + gc.abs()));
                sum += (gk - gc).abs() as f64;
                glow_sum += gc.abs() as f64;
                n += 1;
            }
        }
        let (mean, glow) = (sum / n as f64, glow_sum / n as f64);
        eprintln!("{g:?}: jolteon CPU port vs kiln-comp: mean |glow diff| {mean:.2e} (mean glow {glow:.2e}), max relative {max_rel:.3}");
        assert!(glow > 1e-3, "no glow at all: {glow}");
        // k62: 4.4e-8 / 1.7e-8 / 1.6e-8 mean on these (was ~7e-3 of a 2.7e-2 glow).
        assert!(mean < 1e-4 * glow && max_rel < 1e-3, "jolteon CPU bloom is not Blender's: mean {mean:.2e}, max relative {max_rel:.3}");
    }
}

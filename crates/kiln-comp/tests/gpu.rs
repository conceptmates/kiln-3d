//! GPU tests. They run when `KILN_REQUIRE_GPU=1` (on a free GPU) and are skipped otherwise.
//! Blender parity (SSIM per node) lives in the harness under crates/kiln-comp/parity.

use kiln_comp::{Comp, FlareLight, Glare, Graph, Shot};

fn gpu() -> Option<Comp> {
    if std::env::var("KILN_REQUIRE_GPU").as_deref() != Ok("1") {
        kiln_skip::skip("set KILN_REQUIRE_GPU=1 to run GPU tests");
        return None;
    }
    Some(Comp::new().expect("KILN_REQUIRE_GPU=1 but no GPU adapter"))
}

fn frame(w: u32, h: u32, f: impl Fn(u32, u32) -> [f32; 4]) -> Vec<f32> {
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .flat_map(|(x, y)| f(x, y))
        .collect()
}

#[test]
fn bloom_below_threshold_is_identity() {
    let Some(mut c) = gpu() else { return };
    let (w, h) = (64, 48);
    let px = frame(w, h, |x, y| {
        [x as f32 / 64.0 * 0.5, y as f32 / 48.0 * 0.5, 0.2, 1.0]
    });
    let g = Graph::parse("comp g glare type=bloom quality=high threshold=1 size=0.6").unwrap();
    let out = c.run(&g, &px, w, h).unwrap();
    for (a, b) in px.iter().zip(&out) {
        assert!((a - b).abs() < 1e-6, "{a} vs {b}");
    }
}

#[test]
fn bloom_spreads_a_hot_pixel_symmetrically() {
    let Some(mut c) = gpu() else { return };
    let (w, h) = (128, 128);
    let px = frame(w, h, |x, y| {
        if (x, y) == (64, 64) {
            [50.0, 50.0, 50.0, 1.0]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        }
    });
    let mut out = px.clone();
    c.glare_rgba(&mut out, w, h, &Glare::bloom(1.0, 0.1, 1.0, 0.5))
        .unwrap();
    let at = |x: u32, y: u32| out[((y * w + x) * 4) as usize];
    assert!(at(64, 54) > 0.0 && at(54, 64) > 0.0, "glow reaches 10 px");
    assert!((at(64, 54) - at(54, 64)).abs() < 0.02 * at(64, 54).max(1e-6) + 1e-6);
    assert!(at(64, 64) > 50.0);
}

/// `type=fast` is the Gaussian of any size, for the work of a small one.
#[test]
fn a_fast_blur_is_the_same_blur() {
    let Some(mut c) = gpu() else { return };
    // squares, stripes, one hot pixel; an odd size
    let (w, h) = (1283, 721);
    let px = frame(w, h, |x, y| {
        let a = f32::from(u8::from((x / 90 + y / 70) % 2 == 0));
        let hot = if (x, y) == (400, 300) { 2000.0 } else { 0.0 };
        [a + hot, f32::from(u8::from(x % 7 < 2)), y as f32 / h as f32, 1.0]
    });
    let mut run = |kind: &str, size: &str, extend: bool| {
        let g = Graph::parse(&format!("comp b blur size={size} type={kind} extend={extend}")).unwrap();
        c.run(&g, &px, w, h).unwrap();
        let t = std::time::Instant::now();
        let out = c.run(&g, &px, w, h).unwrap();
        (out, t.elapsed().as_secs_f64() * 1e3)
    };
    for size in ["12", "17", "33,21", "70", "250,180"] {
        for extend in [false, true] {
            let ((a, slow), (b, fast)) = (run("gauss", size, extend), run("fast", size, extend));
            let worst = a.iter().zip(&b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            let most = a.iter().fold(0.0f32, |m, v| m.max(*v));
            eprintln!("size {size} extend {extend}: off by {worst:.4} of {most:.2}, {slow:.1} -> {fast:.1} ms with the copies");
            assert!(worst < 0.012 * most.max(1.0), "size {size} extend {extend}: off by {worst} of {most}");
        }
    }
}

#[test]
fn every_op_runs_on_odd_sizes() {
    let Some(mut c) = gpu() else { return };
    let (w, h) = (101, 37);
    let px = frame(w, h, |x, y| {
        [
            (x % 7) as f32 * 0.6,
            (y % 5) as f32 * 0.5,
            ((x + y) % 3) as f32,
            0.8,
        ]
    });
    let text = "comp a exposure ev=0.5\n\
        comp b glare type=bloom quality=medium size=0.9\n\
        comp c glare in=a type=streaks quality=low streaks=5 angle=17\n\
        comp d glare in=a type=ghosts quality=high\n\
        comp e glare in=a type=simple_star diagonal=true\n\
        comp f glare in=a type=simple_star diagonal=false quality=medium\n\
        comp g mix in=b b=c fac=0.5 blend=screen\n\
        comp h mix in=g b=d fac=e blend=overlay\n\
        comp i blur in=h size=3,7 type=catrom\n\
        comp j filter type=sobel fac=0.5\n\
        comp k hsv hue=0.4 sat=1.2\n\
        comp l color_balance mode=whitepoint in_temp=5000\n\
        comp m curves c=0:0,0.5:0.6,1:1 film_like=true\n\
        comp n lens distort=0.2 dispersion=0.1 fit=true\n\
        comp o lens type=horizontal dispersion=0.2\n\
        comp p ellipse_mask size=0.5,0.5\n\
        comp q alpha_over bg=o fg=f fac=p mode=conjoint\n\
        comp r bright_contrast bright=5 contrast=-30";
    let g = Graph::parse(text).unwrap();
    let out = c.run(&g, &px, w, h).unwrap();
    assert_eq!(out.len(), px.len());
    assert!(out.iter().all(|v| v.is_finite()));
}

#[test]
fn rgb_api_matches_graph() {
    let Some(mut c) = gpu() else { return };
    let (w, h) = (80, 60);
    let px = frame(w, h, |x, y| {
        [
            ((x * y) % 13) as f32 * 0.3,
            (x % 9) as f32 * 0.4,
            (y % 11) as f32 * 0.25,
            1.0,
        ]
    });
    let g = Graph::parse(
        "comp g glare type=bloom quality=high threshold=0.9 smooth=0.2 strength=0.7 size=0.5",
    )
    .unwrap();
    let a = c.run(&g, &px, w, h).unwrap();
    let mut rgb: Vec<[f32; 3]> = px
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut gl = Glare::bloom(0.9, 0.2, 0.7, 0.5);
    gl.quality = kiln_comp::Quality::High;
    c.glare_rgb(&mut rgb, w, h, &gl).unwrap();
    for (p, q) in a.as_chunks::<4>().0.iter().zip(&rgb) {
        for k in 0..3 {
            assert!((p[k] - q[k]).abs() < 1e-5);
        }
    }
}

#[test]
fn fog_glow_is_a_clear_error() {
    let Some(mut c) = gpu() else { return };
    let g = Graph::parse("comp g glare type=fog_glow").unwrap();
    let e = c.run(&g, &vec![1.0; 16 * 16 * 4], 16, 16).unwrap_err();
    assert_eq!(e.code, "E_COMP_UNSUPPORTED");
}

#[test]
fn socket_types_convert_like_blender() {
    let Some(mut c) = gpu() else { return };
    let (w, h) = (17, 9);
    let px = frame(w, h, |_, _| [0.2, 0.5, 0.8, 1.0]);
    let run = |c: &mut Comp, text: &str| c.run(&Graph::parse(text).unwrap(), &px, w, h).unwrap()[0];
    // A float constant is read exactly (floor(1) = 1, not floor(0.99999994)).
    assert_eq!(run(&mut c, "comp m math in=1 op=floor"), 1.0);
    // A colour into a float socket reads its luminance.
    let l = 0.2126 * 0.2 + 0.7152 * 0.5 + 0.0722 * 0.8;
    assert!((run(&mut c, "comp m math in=render op=add b=0") - l).abs() < 1e-6);
    // A vector into a float socket reads the average of x, y, z.
    let v = run(&mut c, "comp v vector_math op=add\ncomp m math op=add b=0");
    assert!((v - 0.5).abs() < 1e-6, "{v}");
    // Vector length of the colour (0.2, 0.5, 0.8).
    let len = run(&mut c, "comp v vector_math op=length");
    assert!((len - (0.04f32 + 0.25 + 0.64).sqrt()).abs() < 1e-6, "{len}");
}

fn shot(frame: f32) -> Shot {
    Shot { frame, ..Default::default() }
}

/// Stops of grain on a grey frame at `frame`.
fn grain(c: &mut Comp, text: &str, w: u32, h: u32, n: f32) -> Vec<f32> {
    c.set_shot(shot(n));
    let out = c.run(&Graph::parse(text).unwrap(), &frame(w, h, |_, _| [0.5, 0.5, 0.5, 1.0]), w, h).unwrap();
    out.chunks(4).map(|p| (p[1] / 0.5).log2()).collect()
}

fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    let (ma, mb) = (mean(a), mean(b));
    let sum = |f: &dyn Fn(f32, f32) -> f32| a.iter().zip(b).map(|(x, y)| f(x - ma, y - mb)).sum::<f32>();
    sum(&|x, y| x * y) / (sum(&|x, _| x * x) * sum(&|_, y| y * y)).sqrt()
}

#[test]
fn grain_is_seeded_per_frame_and_the_same_at_every_resolution() {
    let Some(mut c) = gpu() else { return };
    let line = "comp g grain amount=0.5 size=16";
    let one = grain(&mut c, line, 320, 180, 5.0);
    assert!(one.iter().all(|x| x.abs() <= 0.5001), "amount is the most it moves");
    assert!(one.iter().any(|x| x.abs() > 0.1));
    assert!((one.iter().sum::<f32>() / one.len() as f32).abs() < 0.03, "grain keeps the brightness");
    assert_eq!(one, grain(&mut c, line, 320, 180, 5.0), "a frame rendered again is the same frame");
    assert!(correlation(&one, &grain(&mut c, line, 320, 180, 6.0)).abs() < 0.2, "the next frame is new");
    let other = grain(&mut c, "comp g grain amount=0.5 size=16 seed=7", 320, 180, 5.0);
    assert!(correlation(&one, &other).abs() < 0.2, "a seed is a new pattern");
    // Twice the size, averaged 2x2, is the same grain.
    let big = grain(&mut c, line, 640, 360, 5.0);
    let half: Vec<f32> = (0..180 * 320)
        .map(|i| {
            let (x, y) = (i % 320 * 2, i / 320 * 2);
            (big[y * 640 + x] + big[y * 640 + x + 1] + big[(y + 1) * 640 + x] + big[(y + 1) * 640 + x + 1]) / 4.0
        })
        .collect();
    let r = correlation(&one, &half);
    assert!(r > 0.98, "{r}");
}

#[test]
fn vignette_keeps_the_centre_and_darkens_every_corner_alike() {
    let Some(mut c) = gpu() else { return };
    let (w, h) = (192, 108);
    let px = frame(w, h, |_, _| [0.5, 0.5, 0.5, 1.0]);
    let out = c.run(&Graph::parse("comp v vignette amount=0.4").unwrap(), &px, w, h).unwrap();
    let at = |x: u32, y: u32| out[((y * w + x) * 4) as usize];
    assert_eq!(at(w / 2, h / 2), 0.5);
    let k = at(0, 0);
    assert!((0.3..0.4).contains(&k), "{k}");
    for v in [at(w - 1, 0), at(0, h - 1), at(w - 1, h - 1)] {
        assert!((v - k).abs() < 1e-4, "{v} {k}");
    }
    let off = c.run(&Graph::parse("comp v vignette amount=0").unwrap(), &px, w, h).unwrap();
    assert_eq!(off, px);
}

#[test]
fn flare_follows_its_light_and_goes_with_it() {
    let Some(mut c) = gpu() else { return };
    let (w, h) = (192, 108);
    let px = frame(w, h, |_, _| [0.1, 0.1, 0.1, 1.0]);
    let g = Graph::parse("comp f flare strength=0.5").unwrap();
    let mut run = |at: [f32; 2], seen: f32| {
        c.set_shot(Shot { frame: 0.0, flares: vec![("f".into(), FlareLight { at, seen, color: [1.0; 3] })], ..Default::default() });
        c.run(&g, &px, w, h).unwrap()
    };
    // y is up: a light at the top left is brightest there.
    let out = run([0.25, 0.75], 1.0);
    let best = (0..(w * h) as usize).max_by(|a, b| out[a * 4].total_cmp(&out[b * 4])).unwrap() as u32;
    assert!((best % w).abs_diff(48) <= 2 && (best / w).abs_diff(27) <= 2, "{} {}", best % w, best / w);
    let sum = |v: &[f32]| v.iter().zip(&px).map(|(a, b)| a - b).sum::<f32>();
    let half = run([0.25, 0.75], 0.5);
    assert!((sum(&half) / sum(&out) - 0.5).abs() < 0.01, "half hidden, half the flare");
    assert_eq!(run([0.25, 0.75], 0.0), px, "a hidden light has no flare");
}

/// On Metal wgpu takes work that the card threw away for finished, so Kiln asks Metal: it has to see what wgpu gives to the card.
#[cfg(all(target_os = "macos", feature = "jolteon"))]
#[test]
fn what_wgpu_gives_to_the_card_is_seen() {
    let Some(c) = gpu() else { return };
    let enc = c.device().create_command_encoder(&Default::default());
    let (_, sent) = kiln_comp::Sent::by(|| c.queue().submit([enc.finish()]));
    assert!(sent.runs() > 0);
    sent.ended().unwrap();
}

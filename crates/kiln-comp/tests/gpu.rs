//! GPU tests. They run when `KILN_REQUIRE_GPU=1` (through timed.sh on the box) and are skipped otherwise.
//! Blender parity (SSIM per node) lives in the harness under crates/kiln-comp/parity.

use kiln_comp::{Comp, Glare, Graph};

fn gpu() -> Option<Comp> {
    if std::env::var("KILN_REQUIRE_GPU").as_deref() != Ok("1") {
        eprintln!("skipped: set KILN_REQUIRE_GPU=1 to run GPU tests");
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

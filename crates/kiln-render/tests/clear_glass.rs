//! `mat shadow=clear`: window glass that light goes straight through. Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`);
//! run it alone on the graphics card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 64;

/// What one face of glass (index 1.5) leaves of light at this cosine: 1 - Fresnel.
fn face(c: f64) -> f64 {
    let g = (1.5f64 * 1.5 - 1.0 + c * c).sqrt();
    let (a, b) = ((g - c) / (g + c), (c * (g + c) - 1.0) / (c * (g - c) + 1.0));
    1.0 - 0.5 * a * a * (1.0 + b * b)
}

/// A grey floor under a pane of coloured glass that covers all of it: the light on the floor is the light without the pane times what
/// two faces leave. Under a lamp close behind the pane and under the sky it would be more if bounced rays counted that light again.
#[test]
fn light_through_a_window_is_counted_once() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let base = [0.25, 0.64, 1.0];
    let scene = |world: &str, light: &str, pane: &str| {
        format!(
            "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color={world} strength=1 reflect=0\nmat w base=0.5,0.5,0.5 rough=1 specular=0\n\
             mesh f plane size=6\nobj f mesh=f mat=w\nmat glass base=0.25,0.64,1 transmission=1 rough=0 ior=1.5 {pane}\nmesh p cube size=1\n\
             obj p mesh=p mat=glass pos=0,0,1 scale=200,200,0.05 hide={}\n{light}\ncam C pos=0,0,0.9 rot=0,0,0 lens=60\n",
            pane.is_empty()
        )
    };
    let mean = |f: &Frame| -> [f64; 3] {
        // from sRGB to light
        let to = |v: u8| if v < 11 { f64::from(v) / 255.0 / 12.92 } else { ((f64::from(v) / 255.0 + 0.055) / 1.055).powf(2.4) };
        [0, 1, 2].map(|c| (24..40).flat_map(|y| (24..40).map(move |x| (x, y))).map(|(x, y)| to(f.rgba[((y * N + x) * 4) as usize + c])).sum::<f64>() / 256.0)
    };
    // the even sky: two faces over all directions, by cosine
    let sky = (0..1000).map(|i| ((f64::from(i) + 0.5) / 1000.0).sqrt()).map(|c| face(c).powi(2)).sum::<f64>() / 1000.0;
    let up = face(1.0).powi(2);
    let cases = [
        ("sun", "0,0,0", "light s sun rot=0,0,0 strength=1.5 angle=1", up),
        ("sun at 60 degrees", "0,0,0", "light s sun rot=0,60,0 strength=3 angle=1", face(0.5).powi(2)),
        ("a lamp close behind it", "0,0,0", "light a area pos=0,0,1.2 size=1,1 power=6", 0.0), // the share comes from the picture without the tint
        ("sky", "0.8,0.8,0.8", "", sky),
    ];
    let mut bad = vec![];
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 512) }), ("fast", RenderRequest::fast_final(N, N, 64))] {
        for (name, world, light, leaves) in &cases {
            if mode == "fast" && *name == "sky" {
                continue; // fast lights surfaces by the sky without rays
            }
            let mut look = |pane: &str| {
                s.load(&kiln_lang::parse(&scene(world, light, pane)).unwrap(), &mut Assets::new(".")).unwrap();
                mean(&s.render(&req).unwrap())
            };
            let (open, clear) = (look(""), look("shadow=clear"));
            let share: Vec<f64> = (0..3).map(|c| clear[c] / open[c] / base[c]).collect();
            eprintln!("{mode}, {name}: open {:.4}, through the pane {clear:.4?}: {share:.3?} of its tint, expected {leaves:.3}", open[0]);
            let ok = if *leaves > 0.0 { share.iter().all(|x| (x / leaves - 1.0).abs() < 0.03) } else { share.iter().all(|x| *x > 0.86 && *x < 0.93) };
            if !ok {
                bad.push(format!("{mode}, {name}: {share:.3?} instead of {leaves:.3}"));
            }
            if name.starts_with("sun") {
                let full = look("shadow=full");
                eprintln!("{mode}, {name}: under the pane with its full shadow {:.4}", full[1]);
                // in pt rays that leave the floor find the sun through the glass by chance: noisy, never more than the pane lets by
                let most = if mode == "pt" { 1.03 * leaves * base[1] } else { 0.02 };
                if full[1] > most * open[1] {
                    bad.push(format!("{mode}, {name}: too much light under a pane with a full shadow: {full:?}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// A pane that is in a file twice, the second one turned over so that it shows from both sides, tints the light once: the two lie in
/// one place, and what differs is the last digits of the way to them. 400 m from the middle of the scene those are 0.03 mm.
#[test]
fn a_pane_that_is_there_twice_tints_once() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let modes = [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 64) }), ("fast", RenderRequest::fast_final(N, N, 16))];
    for ((mode, req), (at, tilt)) in modes.iter().flat_map(|m| [(m, (0, 0)), (m, (400, 30))]) {
        let mut look = |panes: usize| {
            let twin = ["", "obj q mesh=p mat=glass parent=g pos=0.3,0.2,0 rot=180,0,20\n"][panes - 1];
            let t = format!(
                "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=0,0,0\nmat w base=0.5,0.5,0.5 rough=1 specular=0\nmesh f plane size=6\nobj f mesh=f mat=w pos={at},0,0\n\
                 mat glass base=0.25,0.64,1 transmission=1 rough=0 ior=1.5 shadow=clear\nmesh p plane size=9\n\
                 obj g pos={at},0,1 rot=0,{tilt},0\nobj p mesh=p mat=glass parent=g\n{twin}\
                 light s sun rot=0,30,0 strength=3 angle=0.5\ncam C pos={at},0,0.9 rot=0,0,0 lens=60\n"
            );
            s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}")), &mut Assets::new(".")).unwrap();
            let f = s.render(req).unwrap().rgba;
            [0, 1, 2].map(|c| f.iter().skip(c).step_by(4).map(|v| f64::from(*v)).sum::<f64>() / f64::from(N * N))
        };
        let (one, two) = (look(1), look(2));
        eprintln!("{mode}, {at} m away: under one pane {one:.2?} of 255, under the same twice {two:.2?}");
        assert!((0..3).all(|c| (one[c] - two[c]).abs() < 1.0), "{mode}, {at} m away: {one:.1?} became {two:.1?}");
    }
}

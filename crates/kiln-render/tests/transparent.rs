//! `render transparent=true`: pictures without the world behind the objects; shadow catchers and holdouts. Needs a GPU (skips without one unless
//! `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 64;

fn look(s: &mut Session, req: &RenderRequest, what: &str) -> Frame {
    let t = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard transparent=true\nworld color=0,0,1 strength=1 reflect=0\n{what}\n\
         cam C pos=0,-5,0 rot=90,0,0 ortho=4\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
    s.render(req).unwrap()
}

#[test]
fn the_world_is_left_out_and_edges_keep_their_colour() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) }), ("fast", RenderRequest::fast_final(N, N, 32))] {
        // a glowing red ball, half as wide as the picture
        let f = look(&mut s, &req, "mat m base=0,0,0 rough=1 specular=0 emit=0.6,0,0 emit_strength=1\nmesh b sphere r=1 segments=64 rings=32\nobj b mesh=b mat=m");
        let px = |x: u32, y: u32| -> [u8; 4] { f.rgba[((y * N + x) * 4) as usize..][..4].try_into().unwrap() };
        assert_eq!((px(2, 2)[3], px(61, 40)[3], px(32, 32)[3]), (0, 0, 255), "{mode}");
        let red = px(32, 32)[0];
        let edge: Vec<[u8; 4]> = f.rgba.as_chunks::<4>().0.iter().copied().filter(|p| p[3] > 40 && p[3] < 215).collect();
        eprintln!("{mode}: {} pixels on the edge, red {red}, on the edge {:?}", edge.len(), edge.first());
        assert!(edge.len() > 30, "{mode}: {}", edge.len());
        assert!(edge.iter().all(|p| p[0].abs_diff(red) <= 6 && p[2] <= 3), "{mode}: {edge:?}");
        let cover = f.rgba.as_chunks::<4>().0.iter().map(|p| f64::from(p[3]) / 255.0).sum::<f64>() / f64::from(N * N);
        assert!((cover - std::f64::consts::PI / 16.0).abs() < 0.004, "{mode}: covers {cover:.4}");
        // fog covers as much as it takes from what is behind it: 1 - exp(-0.5 * 2)
        let f = look(&mut s, &req, "mat v volume=0.5\nmesh m cube size=2\nobj m mesh=m mat=v");
        let a = |r: std::ops::Range<u32>| r.clone().flat_map(|y| r.clone().map(move |x| (x, y))).map(|(x, y)| f64::from(f.rgba[((y * N + x) * 4 + 3) as usize])).sum::<f64>() / f64::from(r.len() as u32).powi(2) / 255.0;
        eprintln!("{mode}: fog covers {:.4}, beside it {:.4}", a(24..40), a(0..8));
        assert!((a(24..40) - (1.0 - (-1.0f64).exp())).abs() < 0.02 && a(0..8) == 0.0, "{mode}");
    }
}

/// A plane that only shows the shadow of a black ball under a sun and an even sky, seen from above: the part of the light that is
/// missing is its alpha. The sky alone: a ball of radius 8 with its middle 12 above hides (8 / 12)^2 of the light under it.
#[test]
fn a_shadow_catcher_shows_only_shadows_and_a_holdout_nothing() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let ball = "mat k base=0,0,0 rough=1 specular=0\nmesh b sphere r=1 segments=64 rings=32\nmesh f plane size=20\nmat w base=0.8,0.8,0.8 rough=1";
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) }), ("fast", RenderRequest::fast_final(N, N, 32))] {
        let mut top = |world: &str, what: &str| {
            let t = format!(
                "kiln 1\nscene t\nrender res={N}x{N} view=Standard transparent=true\nworld color={world} strength=1 reflect=0\n{ball}\n{what}\n\
                 cam C pos=0,0,3.5 rot=0,0,0 ortho=8\n"
            );
            s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
            s.render(&req).unwrap()
        };
        let mean = |f: &Frame, cx: u32, cy: u32, c: usize| {
            (cy - 2..=cy + 2).flat_map(|y| (cx - 2..=cx + 2).map(move |x| (x, y))).map(|(x, y)| f64::from(f.rgba[((y * N + x) * 4) as usize + c])).sum::<f64>() / 25.0 / 255.0
        };
        // 8 pixels a metre, the shadow falls beside the ball
        let floor = "obj f mesh=f mat=w shadow_catcher=true";
        let f = top("0,0,0", &format!("{floor}\nobj b mesh=b mat=k pos=0,0,1.5\nlight s sun rot=0,45,0 strength=3 angle=1"));
        let (umbra, lit) = (mean(&f, 32 - 12, 32, 3).max(mean(&f, 32 + 12, 32, 3)), mean(&f, 32, 58, 3));
        eprintln!("{mode}: sun: in the shadow {umbra:.4}, beside it {lit:.4}, colour {:.4}", mean(&f, 32, 58, 0));
        assert!(umbra > 0.98 && lit < 0.004, "{mode}: {umbra} {lit}");
        // a large ball high above the camera: its part of the sky is known
        let f = top("1,1,1", &format!("{floor}\nobj b mesh=b mat=k pos=0,0,12 scale=8"));
        let at = mean(&f, 32, 32, 3);
        eprintln!("{mode}: sky: under the ball {at:.4}, expected {:.4}", (8.0f64 / 12.0).powi(2));
        assert!((at - (8.0f64 / 12.0).powi(2)).abs() < 0.03, "{mode}: {at}");
        // another catcher (a wall of the footage) casts no shadow on the floor
        let f = top("0,0,0", &format!("{floor}\nobj b mesh=b mat=k pos=0,0,1.5 shadow_catcher=true\nlight s sun rot=0,45,0 strength=3 angle=1"));
        let other = mean(&f, 32 - 12, 32, 3).max(mean(&f, 32 + 12, 32, 3));
        assert!(other < 0.004, "{mode}: {other}");
        // a holdout hides the floor behind it
        let f = top("1,1,1", "obj f mesh=f mat=w\nobj b mesh=b mat=k pos=0,0,1.5 holdout=true");
        let (hole, floor) = (mean(&f, 32, 32, 3), mean(&f, 32, 58, 3));
        eprintln!("{mode}: holdout {hole:.4}, floor {floor:.4}");
        assert!(hole < 0.002 && floor > 0.998, "{mode}: {hole} {floor}");
    }
}

//! Unlit materials (`mat X unlit=true`, jolteon k17, k42, k101): cameras see the base colour, other rays pass. Needs a GPU
//! (skips without one unless `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 96;

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            None
        }
    }
}

/// Seen from above: a grey floor, `rest` on it, a coloured sun.
fn shot(s: &mut Session, req: &RenderRequest, rest: &str) -> Frame {
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=1..10\nrender res={N}x{N} view=Standard\nworld color=0.2,0.3,0.5 strength=0.5\n\
         mat grey base=0.4,0.4,0.4 rough=1 specular=0\nmat flat base=0.6,0.3,0.1 unlit=true\n\
         mat clear base=1,1,1 rough=0 transmission=1 ior=1.0001\n\
         mesh floor plane size=4\nmesh ball sphere r=0.3 seg=48 rings=24\nmesh card plane size=1\nobj Floor mesh=floor mat=grey\n\
         light Sun sun strength=2 color=1,0.4,0.2 rot=30,0,0\ncam C pos=0,0,4 rot=0,0,0 lens=72\n{rest}\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
    s.render(req).unwrap()
}

/// Mean linear colour of the square `r` pixels to every side of `x`, `y`.
fn mean(f: &Frame, x: u32, y: u32, r: u32) -> [f64; 3] {
    let mut c = [0.0; 3];
    for i in (y - r..y + r).flat_map(|y| (x - r..x + r).map(move |x| (y * N + x) * 4)) {
        for (k, c) in c.iter_mut().enumerate() {
            let v = f64::from(f.rgba[i as usize + k]) / 255.0;
            *c += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        }
    }
    c.map(|c| c / f64::from(4 * r * r))
}

fn near(a: [f64; 3], b: [f64; 3], by: f64) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() < by)
}

#[test]
fn unlit_surfaces_show_their_colour_and_nothing_else() {
    let Some(mut s) = session() else { return };
    for (mode, req) in [
        ("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) }),
        ("pt denoised", RenderRequest::pt(N, N, 64)),
        ("fast", RenderRequest::fast_final(N, N, 16)),
    ] {
        let bare = shot(&mut s, &req, "");
        let ball = shot(&mut s, &req, "obj Ball mesh=ball mat=flat pos=0,0,0.31");
        let (c, floor, was) = (mean(&ball, N / 2, N / 2, 6), mean(&ball, N / 2, 82, 8), mean(&bare, N / 2, 82, 8));
        eprintln!("{mode}: ball {c:.3?}, floor beside it {floor:.4?}, without it {was:.4?}");
        assert!(near(c, [0.6, 0.3, 0.1], 0.006), "{mode}: the sun colours an unlit ball: {c:?}");
        // No shadow, no bounced light: the floor does not know the ball.
        assert!(near(floor, was, 0.004), "{mode}: {floor:?} {was:?}");
        // A glow on top of it (glTF: `KHR_materials_unlit` with an emission) is not drawn and lights nothing, as in Blender.
        let glow = shot(&mut s, &req, "mat glow base=0.6,0.3,0.1 unlit=true emit=1,0.5,0.2 emit_strength=4\nobj Ball mesh=ball mat=glow pos=0,0,0.31");
        let (c, floor) = (mean(&glow, N / 2, N / 2, 6), mean(&glow, N / 2, 82, 8));
        assert!(near(c, [0.6, 0.3, 0.1], 0.006) && near(floor, was, 0.004), "{mode}: an unlit ball glows: {c:?} {floor:?} {was:?}");
        // The rim is the ball's colour or the floor's, never dark.
        let least = |f: &Frame| f.rgba.as_chunks::<4>().0.iter().map(|p| p[0]).min().unwrap_or(0);
        assert!(least(&ball) + 6 >= least(&bare), "{mode}: {} {}", least(&ball), least(&bare));
    }
}

/// Blender's importer lets only camera rays see an unlit surface: glass in front of it shows what is behind it.
#[test]
fn glass_does_not_show_unlit_surfaces_in_pt() {
    let Some(mut s) = session() else { return };
    let req = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) };
    let pane = "obj Pane mesh=card mat=clear pos=0,0,1 scale=0.6";
    let bare = mean(&shot(&mut s, &req, pane), N / 2, N / 2, 6);
    let card = mean(&shot(&mut s, &req, &format!("obj Card mesh=card mat=flat pos=0,0,0.5\n{pane}")), N / 2, N / 2, 6);
    eprintln!("through glass: {card:.4?}, without the card {bare:.4?}");
    assert!(near(card, bare, 0.006), "{card:?} {bare:?}");
}

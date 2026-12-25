//! See-through surfaces behind one another each cover their own share of a pixel, whichever triangle the ray meets. Needs a
//! Vulkan ray-query or Metal GPU; skips without one unless `KILN_REQUIRE_GPU=1`.
use kiln_render::{Assets, Denoise, RenderRequest, Session};

const W: u32 = 96;
const COVER: f32 = 90.0 / 255.0;

#[test]
fn cards_behind_each_other_add_up_on_both_triangles() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(_) => return kiln_skip::skip("no GPU"),
    };
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("see_through");
    std::fs::create_dir_all(&dir).unwrap();
    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp).encode(&[255, 255, 255, 90].repeat(4), 2, 2, image_webp::ColorType::Rgba8).unwrap();
    std::fs::write(dir.join("card.webp"), webp).unwrap();
    // white cards before a black world: the red channel is the share of the pixel they cover together
    for n in 1..=4 {
        let mut t = String::from(
            "kiln 1\nscene t\ntimeline fps=24 frames=0..0\nrender view=Standard\nworld color=0,0,0\ncam Cam ortho=2 pos=0,-3,0 rot=90,0,0\n\
             mat m base=1,1,1 unlit=true alpha=blend base_tex=\"card.webp\"\nmesh p plane size=2 mat=m\n",
        );
        for i in 0..n {
            t += &format!("obj C{i} mesh=p pos=0,{},0 rot=90,0,0\n", i as f32 * 0.3);
        }
        let scene = kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}"));
        let id = s.load(&scene, &mut Assets::new(&dir)).expect("load");
        let req = RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(W, W, 64) };
        let f = s.render_frame(0, &req).expect("render").rgba;
        s.unload(id).expect("unload");
        let light = |b: u8| match f32::from(b) / 255.0 {
            x if x > 0.04045 => ((x + 0.055) / 1.055).powf(2.4),
            x => x / 12.92,
        };
        let mean = |on: &dyn Fn(u32, u32) -> bool| {
            let v: Vec<f32> = (0..W * W).filter(|i| on(i % W, i / W)).map(|i| light(f[i as usize * 4])).collect();
            v.iter().sum::<f32>() / v.len() as f32
        };
        // the four parts between the diagonals: a card is cut along one of them
        let parts = [
            mean(&|x, y| x > y + 4 && x + y + 4 < W),
            mean(&|x, y| x > y + 4 && x + y > W + 4),
            mean(&|x, y| x + 4 < y && x + y + 4 < W),
            mean(&|x, y| x + 4 < y && x + y > W + 4),
        ];
        let want = 1.0 - (1.0 - COVER).powi(n);
        assert!(parts.iter().all(|p| (p - want).abs() < 0.02), "{n} cards: {parts:?}, not {want}");
    }
}

/// A thing with `camera=off` keeps its holes and its open back for the rays that do meet it: a mirror under such a card shows the
/// sky behind it. On the Mac a ray that had been let through asked once more at the same place and took the whole card for solid.
#[test]
fn a_card_the_camera_does_not_see_is_open_in_a_mirror() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(_) => return kiln_skip::skip("no GPU"),
    };
    let mut bad = vec![];
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(W, W, 16) }), ("fast", RenderRequest::fast_final(W, W, 8))] {
        let mut look = |card: &str| {
            let t = format!(
                "kiln 1\nscene t\nrender view=Standard\nworld color=0.6,0.6,0.6\nmat mirror base=1,1,1 metal=1 rough=0\nmat back base=0,0,0 rough=1 specular=0 cull=true\n\
                 mat hole base=0,0,0,0 rough=1 specular=0 alpha=mask\nmat clear base=0,0,0,0 rough=1 specular=0 alpha=blend\nmesh m plane size=4\n\
                 obj Mirror mesh=m mat=mirror\n{card}cam C pos=0,0,4 rot=0,0,0 lens=50\n"
            );
            let id = s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}")), &mut Assets::new(".")).expect("load");
            let f = s.render(&req).expect("render").rgba;
            s.unload(id).expect("unload");
            f.as_chunks::<4>().0.iter().map(|p| f64::from(p[1])).sum::<f64>() / f64::from(W * W)
        };
        let open = look("");
        // the front of the card is a black thing in the mirror
        let front = look("obj Card mesh=m mat=back pos=0,0,1 rot=180,0,0 camera=off\n");
        assert!(front < 0.5 * open, "{mode}: the card is not in the mirror: {front:.1} of {open:.1}");
        for mat in ["back", "hole", "clear"] {
            let got = look(&format!("obj Card mesh=m mat={mat} pos=0,0,1 camera=off\n"));
            eprintln!("{mode}, {mat}: {got:.2} of 255, without the card {open:.2}, its front {front:.2}");
            if (got - open).abs() > 1.0 {
                bad.push(format!("{mode}, {mat}: {got:.1} instead of {open:.1}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// A stained window is out of view (`camera=off`), or stands above the camera: the light that comes through it has its colour in both.
#[test]
fn window_glass_the_camera_does_not_see_still_colours_the_light() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(_) => return kiln_skip::skip("no GPU"),
    };
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(W, W, 16) }), ("fast", RenderRequest::fast_final(W, W, 8))] {
        // the mean of each colour
        let mut look = |pane: &str| {
            let t = format!(
                "kiln 1\nscene t\nrender view=Standard\nworld color=0,0,0\nmat w base=0.8,0.8,0.8 rough=1 specular=0\n\
                 mat pane base=1,0.1,0.1 transmission=1 rough=0 shadow=clear\nmesh m plane size=4\nmesh p plane size=4 mat=pane\nobj Floor mesh=m mat=w\n\
                 {pane}light s sun rot=0,0,0 strength=2 angle=0.5\ncam C pos=0,0,0.9 rot=0,0,0 lens=40\n"
            );
            let id = s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}")), &mut Assets::new(".")).expect("load");
            let f = s.render(&req).expect("render").rgba;
            s.unload(id).expect("unload");
            [0, 1, 2].map(|c| f.as_chunks::<4>().0.iter().map(|p| f64::from(p[c])).sum::<f64>() / f64::from(W * W))
        };
        let (seen, unseen, none) = (look("obj P mesh=p pos=0,0,1\n"), look("obj P mesh=p pos=0,0,1 camera=off\n"), look(""));
        eprintln!("{mode}: under the pane {seen:.1?}, out of view {unseen:.1?}, without it {none:.1?} of 255");
        assert!(seen[0] > 0.6 * none[0] && seen[1] < 0.6 * none[1], "{mode}: the pane gives no red light");
        assert!(seen.iter().zip(unseen).all(|(a, b)| (a - b).abs() < 1.0), "{mode}: {unseen:.1?} instead of {seen:.1?}");
    }
}

/// A body that is there only for its shadow, with a clear copy of it in the same place: the shadow is whole, whichever of the two
/// triangles a ray gets.
#[test]
fn a_clear_copy_in_the_same_place_does_not_open_a_shadow() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(_) => return kiln_skip::skip("no GPU"),
    };
    let (solid, clear) = ("obj Solid mesh=c mat=solid pos=0.1,0.2,1 camera=off\n", "obj Clear mesh=c mat=clear pos=0.1,0.2,1 camera=off\n");
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(W, W, 16) }), ("fast", RenderRequest::fast_final(W, W, 8))] {
        let mut look = |cards: &str| {
            let t = format!(
                "kiln 1\nscene t\nrender view=Standard\nworld color=0,0,0\nmat w base=0.8,0.8,0.8 rough=1 specular=0\nmat solid base=0,0,0 rough=1 specular=0\n\
                 mat clear base=0,0,0,0 rough=1 specular=0 alpha=blend\nmesh m plane size=4\nmesh c plane size=4\nobj Floor mesh=m mat=w\n\
                 {cards}light s sun rot=0,0,0 strength=2 angle=0.5\ncam C pos=0,0,4 rot=0,0,0 lens=80\n"
            );
            let id = s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}")), &mut Assets::new(".")).expect("load");
            let f = s.render(&req).expect("render").rgba;
            s.unload(id).expect("unload");
            f.as_chunks::<4>().0.iter().map(|p| f64::from(p[1])).sum::<f64>() / f64::from(W * W)
        };
        let open = look("");
        for (name, cards) in [("alone", solid.to_string()), ("before the clear one", format!("{solid}{clear}")), ("after it", format!("{clear}{solid}"))] {
            let got = look(&cards);
            eprintln!("{mode}, the solid one {name}: {got:.2} of 255, open {open:.2}");
            assert!(got < 0.1 * open, "{mode}, the solid one {name}: light in its shadow: {got:.1} of {open:.1}");
        }
    }
}

/// A thing with `camera=off` throws the shadow of what is there of it and not of its whole triangles: leaves out of view, a stencil
/// before a lamp. One alone, and five that become one at the upload; also when glass in the scene tints shadows.
#[test]
fn a_card_the_camera_does_not_see_throws_the_shadow_of_its_picture() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(_) => return kiln_skip::skip("no GPU"),
    };
    let mut bad = vec![];
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(W, W, 16) }), ("fast", RenderRequest::fast_final(W, W, 8))] {
        for glass in ["", "mat g base=1,0.5,0.5 transmission=1 rough=0 ior=1.5\nmesh b cube size=0.2\nobj G mesh=b mat=g pos=1.8,1.8,1.6\n"] {
            let mut look = |mat: &str, n: usize| {
                let cards: String = (0..n).map(|i| format!("mesh c{i} plane size=4\nobj Card{i} mesh=c{i} mat={mat} pos=0,0,1.{i} camera=off\n")).collect();
                let t = format!(
                    "kiln 1\nscene t\nrender view=Standard\nworld color=0,0,0\nmat w base=0.8,0.8,0.8 rough=1 specular=0\nmat solid base=0,0,0 rough=1 specular=0\n\
                     mat hole base=0,0,0,0 rough=1 specular=0 alpha=mask\nmat clear base=0,0,0,0 rough=1 specular=0 alpha=blend\nmesh m plane size=4\nobj Floor mesh=m mat=w\n\
                     {glass}{cards}light s sun rot=0,0,0 strength=2 angle=0.5\ncam C pos=0,0,4 rot=0,0,0 lens=80\n"
                );
                let id = s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}")), &mut Assets::new(".")).expect("load");
                let f = s.render(&req).expect("render").rgba;
                s.unload(id).expect("unload");
                f.as_chunks::<4>().0.iter().map(|p| f64::from(p[1])).sum::<f64>() / f64::from(W * W)
            };
            let open = look("hole", 0);
            for n in [1, 5] {
                let dark = look("solid", n);
                assert!(dark < 0.1 * open, "{mode}: {n} solid cards throw no shadow: {dark:.1} of {open:.1}");
                for mat in ["hole", "clear"] {
                    let got = look(mat, n);
                    eprintln!("{mode}, {n} x {mat}{}: {got:.2} of 255, without them {open:.2}, solid {dark:.2}", if glass.is_empty() { "" } else { ", glass" });
                    if (got - open).abs() > 1.0 {
                        bad.push(format!("{mode}, {n} x {mat}: {got:.1} instead of {open:.1}"));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

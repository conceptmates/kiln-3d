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

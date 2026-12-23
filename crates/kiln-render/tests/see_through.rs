//! See-through surfaces behind one another each cover their own share of a pixel, whichever triangle the ray meets. Needs a
//! Vulkan ray-query or Metal GPU; skips without one unless `KILN_REQUIRE_GPU=1`.
use kiln_render::{Assets, RenderRequest, Session};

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

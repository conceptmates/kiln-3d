//! Still water seen very flat mirrors what stands behind it at its place (jolteon k147). Needs a Vulkan ray-query or Metal GPU;
//! skips without one unless `KILN_REQUIRE_GPU=1`.
use kiln_render::{Assets, RenderRequest, Session};

const R: u32 = 96;

#[test]
fn water_mirrors_the_far_shore_without_a_step() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(_) => return kiln_skip::skip("no GPU"),
    };
    // a red shore 17.7 m high under a blue one, 1000 m away, over a mirror two metres below the eye
    let t = "kiln 1\nscene t\ntimeline fps=24 frames=0..0\nrender view=Standard x={\"eevee\":{\"use_raytracing\":true}}\nworld color=0,0,0\n\
             mat Red base=0,0,0 specular=0 emit=1,0,0 emit_strength=1\nmat Blue base=0,0,0 specular=0 emit=0,0,1 emit_strength=1\n\
             mat Water base=1,1,1 metal=1 rough=0\nmesh w plane size=1\nmesh sea plane size=1990\n\
             obj Low mesh=w mat=Red pos=0,1000,7.7 rot=90,0,0 scale=900,20,1\nobj High mesh=w mat=Blue pos=0,1000,67.7 rot=90,0,0 scale=900,100,1\n\
             obj Sea mesh=sea mat=Water\ncam Cam lens=300 clip=0.1,5000 pos=0,0,2 rot=90,0,0\n";
    let scene = kiln_lang::parse(t).unwrap_or_else(|e| panic!("{e:?}"));
    s.load(&scene, &mut Assets::new(std::path::Path::new("."))).expect("load");
    for req in [RenderRequest { spp: 16, ..RenderRequest::fast(R, R) }, RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(R, R, 256) }] {
        let f = s.render_frame(0, &req).expect("render").rgba;
        let seen: String = (0..R)
            .map(|y| ((y * R + R / 2) * 4) as usize)
            .map(|i| (f32::from(f[i]), f32::from(f[i + 2])))
            .map(|(r, b)| if r > 100.0 && r > 1.3 * b { 'r' } else if b > 100.0 && b > 1.3 * r { 'b' } else { '.' })
            .collect();
        // up: the shore itself; down: the same upside down. In pt a mirror of rough=0 is a little soft when seen so flat
        let (up, down) = seen.split_at(R as usize / 2);
        assert!(up[..24].bytes().all(|c| c == b'b') && up[28..46].bytes().all(|c| c == b'r'), "{:?} {seen}", req.mode);
        assert!(down[5..18].bytes().all(|c| c == b'r') && down[36..].bytes().all(|c| c == b'b'), "{:?} {seen}", req.mode);
    }
}

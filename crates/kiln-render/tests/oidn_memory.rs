//! Open Image Denoise out of memory: less scratch memory first, then an error, never a worse picture. The failure is
//! forced with `KILN_OIDN_FAIL_MB` (every scratch cap above it runs out of memory). Its own test binary, one test,
//! because it changes the environment. Needs a GPU, `KILN_TEST_SCENES` and `KILN_OIDN`.

use kiln_render::{Cut, Denoise, GltfOptions, GltfScene, RenderRequest, Session, VideoOptions};
use std::path::PathBuf;

#[test]
fn out_of_memory_retries_then_fails() {
    std::env::remove_var("KILN_OIDN_FAIL_MB");
    std::env::remove_var("KILN_OIDN_MAX_MB");
    let required = std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1");
    let scenes = std::env::var_os("KILN_TEST_SCENES").map(PathBuf::from).unwrap_or_default();
    let mut s = match Session::new() {
        Ok(s) if scenes.join("product_pbr/scene.glb").is_file() => s,
        Ok(_) | Err(_) if !required => {
            kiln_skip::skip("no GPU or no test scenes (set KILN_TEST_SCENES)");
            return;
        }
        Ok(_) => panic!("KILN_REQUIRE_GPU=1 but no test scenes"),
        Err(e) => panic!("KILN_REQUIRE_GPU=1 but {e}"),
    };
    if let Err(why) = s.oidn() {
        kiln_skip::skip(format!("no Open Image Denoise ({why}; set KILN_OIDN)"));
        return;
    }
    let shot = s
        .load_source(Box::new(GltfScene::load(&scenes.join("product_pbr"), &GltfOptions::default()).unwrap()))
        .unwrap();
    let req = RenderRequest::pt(320, 180, 4);
    assert_eq!(req.denoise, Denoise::Oidn);

    // 256 MB asked for, against 1024 and 512 MB failing: the same filters, so the same picture.
    std::env::set_var("KILN_OIDN_MAX_MB", "256");
    let want = s.render(&req).unwrap();
    std::env::remove_var("KILN_OIDN_MAX_MB");
    std::env::set_var("KILN_OIDN_FAIL_MB", "300");
    let got = s.render(&req).unwrap();
    assert!(s.last_denoise().0.starts_with("oidn-"), "{:?}", s.last_denoise());
    assert!(want.rgba == got.rgba, "the picture after two failed tries differs");

    // Nothing works: a picture and a film end with an error that says what to do.
    std::env::set_var("KILN_OIDN_FAIL_MB", "0");
    let e = s.render(&req).unwrap_err().to_string();
    assert!(e.contains("out of memory") && e.contains("denoise=kiln"), "{e}");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let film = s.render_sequence(
        &[Cut { shot, start: 0, frames: 2 }],
        &req,
        &dir.join("oidn_memory.mp4"),
        &VideoOptions::default(),
    );
    assert!(film.unwrap_err().to_string().contains("out of memory"));
    // Asked for by name, Kiln's own denoiser still runs; so does none.
    for (d, name) in [(Denoise::Kiln, "kiln"), (Denoise::Off, "off")] {
        s.render(&RenderRequest { denoise: d, ..req }).unwrap();
        assert_eq!(s.last_denoise().0, name);
    }

    // Memory is back: the same session denoises again.
    std::env::remove_var("KILN_OIDN_FAIL_MB");
    s.render(&req).unwrap();
    assert!(s.last_denoise().0.starts_with("oidn-"));
}

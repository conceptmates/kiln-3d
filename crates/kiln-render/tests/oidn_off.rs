//! `KILN_OIDN=off`: path tracing falls back to Kiln's own denoiser and the status says why. Its own test binary
//! because the setting is read once per process. Needs a GPU and `KILN_TEST_SCENES` (skips without, unless
//! `KILN_REQUIRE_GPU=1`).

use kiln_render::{Denoise, GltfOptions, GltfScene, RenderRequest, Session};
use std::path::PathBuf;

#[test]
fn oidn_off_falls_back_to_kiln() {
    std::env::set_var("KILN_OIDN", "off");
    let status = kiln_render::oidn_status().unwrap_err();
    assert!(
        status.contains("disabled") || status.contains("oidn feature"),
        "{status}"
    );
    let required = std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1");
    let scenes = std::env::var_os("KILN_TEST_SCENES")
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut s = match Session::new() {
        Ok(s) if scenes.join("product_pbr/scene.glb").is_file() => s,
        Ok(_) | Err(_) if !required => {
            kiln_skip::skip("no GPU or no test scenes (set KILN_TEST_SCENES)");
            return;
        }
        Ok(_) => panic!("KILN_REQUIRE_GPU=1 but no test scenes"),
        Err(e) => panic!("KILN_REQUIRE_GPU=1 but {e}"),
    };
    s.load_source(Box::new(
        GltfScene::load(&scenes.join("product_pbr"), &GltfOptions::default()).unwrap(),
    ))
    .unwrap();
    assert!(s.oidn().is_err());
    let f = s
        .render(&RenderRequest {
            denoise: Denoise::Oidn,
            ..RenderRequest::pt(96, 54, 2)
        })
        .unwrap();
    assert_eq!(f.rgba.len(), 96 * 54 * 4);
    assert_eq!(s.last_denoise().0, "kiln");
}

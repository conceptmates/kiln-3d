//! Skinned meshes far from their rest pose (jolteon patches k126, k185). Needs a GPU (skips without one unless
//! `KILN_REQUIRE_GPU=1`); run it alone on the card.

use kiln_render::{Assets, Denoise, RenderRequest, Session};
use std::time::Instant;

mod balls;

const N: u32 = 256;

/// Both balls lie on each other in the rest pose and stand apart in the picture. With only a refit a ray near one of them
/// searches both; the renderer sees that and builds the tree anew, once, and the picture stays the same. Fur on them gets a new tree
/// too, at its first view: before that all its hairs lie in one point, and a tree built then would stay useless.
#[test]
fn parts_that_come_apart_get_a_new_search_tree() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("balls.glb"), balls::glb(400)).unwrap();
    let text = |fur: &str| format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..10\nrender res={N}x{N} view=Standard\nworld color=0.5,0.6,0.7\n\
         mat m base=0.6,0.5,0.4 rough=0.6\nmesh floor plane size=12 mat=m\nobj Floor mesh=floor pos=0,0,-0.5\n\
         mesh balls from \"balls.glb#Balls\"\nobj Rig\nobj A parent=Rig\nobj B parent=Rig\nskin Rig root=Rig joints=A,B\n\
         obj Balls mesh=balls mat=m skin=Rig parent=Rig\nlight Sun sun strength=2 rot=40,0,30\n\
         cam C pos=0,-6,1.5 rot=80,0,0 lens=50\nclip m\ntrack m A.pos linear 0:-0.8,0,0 10:-1,0,0\ntrack m B.pos linear 0:0.8,0,0 10:1,0,0\n{fur}"
    );
    let mean = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / a.len() as f64;
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 64) };
    let fur = "mat fur base=0.5,0.3,0.2 rough=0.5\nstrands Balls count=60000 length=0.08 width=0.001 mat=fur\n";
    // another tree gives a ray other hairs of those that touch, so noise stays between two pictures of fur
    for (mode, req, fur, trees, most) in [("pt", pt, "", 1, 0.1), ("fast", RenderRequest::fast_final(N, N, 64), "", 1, 0.1), ("pt, fur", pt, fur, 2, 3.0)] {
        let scene = kiln_lang::parse(&text(fur)).unwrap();
        let mut look = |only_refit: bool| {
            // read when a scene is loaded; this is the only test in this program
            if only_refit { std::env::set_var("KILN_BLAS_REBUILD", "0") } else { std::env::remove_var("KILN_BLAS_REBUILD") }
            s.load(&scene, &mut Assets::new(dir)).unwrap();
            let loaded = s.render(&req).unwrap().rgba; // kernels and buffers, before any frame is set
            let t = Instant::now();
            let frames: Vec<Vec<u8>> = [0, 5, 10].map(|f| {
                s.set_frame(f).unwrap();
                s.render(&req).unwrap().rgba
            }).into();
            let ms = t.elapsed().as_secs_f64() * 1e3 / 3.0;
            if req.mode == pt.mode {
                let off = mean(&loaded, &frames[0]);
                assert!(off < 0.1, "{mode}: a scene that was only loaded is not in the pose of its first frame: {off}");
            }
            (frames.concat(), ms, s.trees_built())
        };
        let ((old, slow, none), (new, quick, built)) = (look(true), look(false));
        let (off, one) = (mean(&old, &new), old.len() / 3);
        let seen = old[..one].iter().zip(&old[2 * one..]).filter(|(a, b)| a.abs_diff(**b) > 20).count();
        eprintln!("{mode}: {slow:.1} ms a frame with refits only, {quick:.1} ms with {built} new trees; {off:.4} of 255 off");
        assert_eq!((none, built), (0, trees), "{mode}");
        assert!(seen > 1000, "{mode}: the balls do not move");
        assert!(off < most, "{mode}: {off}");
        assert!(fur.is_empty() || quick < slow, "{mode}: {quick} ms instead of {slow}");
    }
}

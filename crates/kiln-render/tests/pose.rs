//! Skinned meshes far from their rest pose (jolteon patch k126). Needs a GPU (skips without one unless
//! `KILN_REQUIRE_GPU=1`); run it alone on the card.

use kiln_render::{Assets, Denoise, RenderRequest, Session};
use std::time::Instant;

mod balls;

const N: u32 = 256;

/// Both balls lie on each other in the rest pose and stand apart in the picture. With only a refit a ray near one of them
/// searches both; the renderer sees that and builds the tree anew, once, and the picture stays the same.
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
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..10\nrender res={N}x{N} view=Standard\nworld color=0.5,0.6,0.7\n\
         mat m base=0.6,0.5,0.4 rough=0.6\nmesh floor plane size=12 mat=m\nobj Floor mesh=floor pos=0,0,-0.5\n\
         mesh balls from \"balls.glb#Balls\"\nobj Rig\nobj A parent=Rig\nobj B parent=Rig\nskin Rig root=Rig joints=A,B\n\
         obj Balls mesh=balls mat=m skin=Rig parent=Rig\nlight Sun sun strength=2 rot=40,0,30\n\
         cam C pos=0,-6,1.5 rot=80,0,0 lens=50\nclip m\ntrack m A.pos linear 0:-0.8,0,0 10:-1,0,0\ntrack m B.pos linear 0:0.8,0,0 10:1,0,0\n"
    );
    let scene = kiln_lang::parse(&t).unwrap();
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 64) }), ("fast", RenderRequest::fast_final(N, N, 64))] {
        let mut look = |only_refit: bool| {
            // read when a scene is loaded; this is the only test in this program
            if only_refit { std::env::set_var("KILN_BLAS_REBUILD", "0") } else { std::env::remove_var("KILN_BLAS_REBUILD") }
            s.load(&scene, &mut Assets::new(dir)).unwrap();
            s.render(&req).unwrap(); // kernels and buffers
            let t = Instant::now();
            let frames: Vec<Vec<u8>> = [0, 5, 10].map(|f| {
                s.set_frame(f).unwrap();
                s.render(&req).unwrap().rgba
            }).into();
            (frames, t.elapsed().as_secs_f64() * 1e3 / 3.0, s.trees_built())
        };
        let ((old, slow, none), (new, quick, built)) = (look(true), look(false));
        let off = old.iter().flatten().zip(new.iter().flatten()).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / (old.len() * old[0].len()) as f64;
        let seen = old[0].iter().zip(&old[2]).filter(|(a, b)| a.abs_diff(**b) > 20).count();
        eprintln!("{mode}: {slow:.1} ms a frame with refits only, {quick:.1} ms with {built} new tree; {off:.4} of 255 off");
        assert_eq!((none, built), (0, 1), "{mode}");
        assert!(seen > 1000, "{mode}: the balls do not move");
        assert!(off < 0.1, "{mode}: {off}");
    }
}

//! Bodies nobody sees rest (jolteon patch k136). Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it
//! one at a time on a shared card.

use kiln_render::{Assets, Denoise, RenderRequest, Session};

mod balls;

const N: u32 = 192;

/// Two balls on bones that come and go: while they are hidden they cost no memory (on Vulkan), and every picture is the same as when
/// they are kept up all the time, also where they come or go while the shutter is open.
#[test]
fn hidden_bodies_give_their_memory_back() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("hidden_balls.glb"), balls::glb(400)).unwrap();
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..12\nrender res={N}x{N} view=Standard\nworld color=0.5,0.6,0.7\n\
         mat m base=0.6,0.5,0.4 rough=0.6\nmesh floor plane size=12 mat=m\nobj Floor mesh=floor pos=0,0,-0.5\n\
         mesh balls from \"hidden_balls.glb#Balls\"\nobj Rig\nobj A parent=Rig\nobj B parent=Rig\nskin Rig root=Rig joints=A,B\n\
         obj Balls mesh=balls mat=m skin=Rig parent=Rig\nlight Sun sun strength=2 rot=40,0,30\n\
         cam C pos=0,-6,1.5 rot=80,0,0 lens=50\nclip m\ntrack m A.pos linear 0:-0.2,0,0 12:-1.4,0,0\ntrack m B.pos linear 0:0.2,0,0 12:1.4,0,0\n\
         track m Balls.vis step 0:1 4:0 8:1\n"
    );
    let scene = kiln_lang::parse(&t).unwrap();
    // 4 and 8: they go and come in the middle of the shutter
    let frames = [2, 4, 5, 7, 8, 10];
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 32) }), ("fast", RenderRequest { spp: 16, ..RenderRequest::fast(N, N) })] {
        for shutter in [0.0, 0.5] {
            let mut look = |keep: bool| {
                // read when a scene is loaded; this is the only test in this program
                if keep { std::env::set_var("KILN_KEEP_HIDDEN", "1") } else { std::env::remove_var("KILN_KEEP_HIDDEN") }
                s.load(&scene, &mut Assets::new(dir)).unwrap();
                s.set_shutter(Some(shutter));
                frames.map(|f| {
                    s.set_frame(f).unwrap();
                    let p = s.render(&req).unwrap().rgba;
                    (p, s.memory().allocated_bytes >> 20)
                })
            };
            let (old, new) = (look(true), look(false));
            let off = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / a.len() as f64;
            for (i, f) in frames.iter().enumerate() {
                let d = off(&old[i].0, &new[i].0);
                eprintln!("{mode} shutter {shutter} frame {f}: {} MiB kept up, {} MiB; {d:.5} of 255 off", old[i].1, new[i].1);
                // a tree built when they come back may hand a ray that grazes two triangles the other one (as k126 does)
                assert!(d == 0.0 || (*f >= 8 && d < 0.1), "{mode} {shutter} f{f}: {d}");
            }
            // (a second scene is loaded while the first one is still there: only pictures of one load compare)
            let used = |p: &[(Vec<u8>, u64)]| (p[0].1, p[2].1);
            let ((shown, hidden), kept) = (used(&new), used(&old));
            // on Metal hidden bodies keep their structures (they are not bent there either), so nothing may change
            let right = if cfg!(target_os = "macos") { shown == hidden } else { shown >= hidden + 20 };
            assert!(kept.0 == kept.1 && right, "{mode}: memory shown and hidden: {shown} {hidden}, kept up {kept:?}");
            assert!(off(&old[0].0, &old[2].0) > 1.0, "{mode}: they never went");
        }
    }
}

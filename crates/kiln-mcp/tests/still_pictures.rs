//! `render still=auto` for a film written as pictures. GPU: run with `--include-ignored` through the GPU lock.
#![cfg(feature = "render")]
use kiln_mcp::backend::{FrameReq, NativeMode, RenderBackend};
use kiln_mcp::gpu::GpuRender;
use kiln_mcp::jobs::{render_worker, JobState, Jobs, NativeWork};
use std::sync::Arc;
use std::time::Duration;

const SCENE: &str = "kiln 1
scene s
timeline fps=30 frames=0..9
render mode=pt still=auto
world color=0.5,0.6,0.8 strength=1
mat grey base=0.6,0.6,0.6 rough=0.8
mat red base=0.8,0.1,0.05 rough=0.4
mesh box cube size=1
obj Floor mesh=box pos=0,0,-0.05 scale=8,8,0.1 mat=grey
obj Toy mesh=box pos=-1,0,0.2 scale=0.3,0.3,0.4 mat=red
light Lamp area size=1,1 power=90 pos=0.5,-0.5,2.8
cam C pos=0,-4.4,1.4 rot=78,0,0 lens=32
clip go
track go Toy.pos linear 0:-1,0,0.2 9:-0.2,0,0.2
";

#[test]
#[ignore = "GPU: cargo test -- --include-ignored (through the GPU lock)"]
fn pictures_are_joined_as_the_film_is_and_the_reply_says_so() {
    let dir = std::env::temp_dir().join(format!("kiln-mcp-still-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let scene = Arc::new(kiln_lang::parse(SCENE).unwrap());
    let req = FrameReq::new(NativeMode::Pt, [160, 96], 8, kiln_ir::Denoise::Off);
    let frames: Vec<i32> = (0..6).collect();

    let jobs = Arc::new(Jobs::default());
    let mut w = render_worker(Box::new(|| Ok(Box::new(GpuRender::new()?) as _)), jobs.clone());
    let mut render = |out: &str, frames: &[i32], layers| {
        let id = jobs.add("pt".into(), frames.len());
        w.send(NativeWork {
            scene: scene.clone(),
            dir: dir.clone(),
            frames: frames.to_vec(),
            fps: 30.0,
            req,
            out: Some(dir.join(out)),
            video: false,
            keep_image: false,
            inline: false,
            stills: vec![],
            layers,
            job: Some(id),
            reply: None,
            review: None,
            probe: None,
            tune: None,
        });
        match &jobs.wait(&[id], Duration::from_secs(600))[0].state {
            JobState::Done(t) => t.clone(),
            s => panic!("{s:?}"),
        }
    };
    let said = render("f_####.png", &frames, None);
    assert!(said.contains("\nstill: ") && said.contains("less rays") && !said.contains("in full"), "{said}");
    // one picture alone is traced in full, and there is nothing to say
    let one = render("one.png", &[3], None);
    assert!(!one.contains("still:"), "{one}");
    let ask = kiln_mcp::layerfile::Ask { names: vec!["depth".into()], exr: true, png: false };
    let deep = render("d_####.png", &frames, Some(ask));
    assert!(deep.contains("still: off, layers need the whole frame"), "{deep}");
    drop(w);

    // the very pictures of the film
    let mut b = GpuRender::new().unwrap();
    b.sync(&scene, &dir).unwrap();
    let mut film = vec![];
    let mut each = |_: i32, img: &kiln_oracle::Image| {
        film.push(img.clone());
        Ok(())
    };
    b.video(&frames, 30.0, &|_| req, &dir.join("film.mp4"), &mut each, &mut |_| Ok(false)).unwrap();
    let file = |n: &str| std::fs::read(dir.join(n)).unwrap();
    for (f, img) in film.iter().enumerate() {
        assert!(file(&format!("f_{f:04}.png")) == b.png(img), "frame {f}");
    }
    assert!(file("one.png") != file("f_0003.png") && file("one.png") == file("d_0003.png"));
    let _ = std::fs::remove_dir_all(&dir);
}

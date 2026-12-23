//! `cargo run --release -p kiln-seq --example seq_bench -- <work dir>`: 1080p timings.
//! 1. composite only: 3 layers (scene-size texture, image, text) + yuv420p convert, waited per frame;
//! 2. a 10 s 3-strip edit (colour/image/text), and 3. the same with a scene strip, both with 2 sounds.
use kiln_mcp::gpu::EditScenes;
use kiln_seq::gpu::{Gpu, Op, Src, TexKind};
use std::path::Path;
use std::process::Command;
use std::time::Instant;

fn gen(args: &[&str]) {
    let ok = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

fn main() {
    let dir = std::env::args().nth(1).expect("work dir");
    let d = Path::new(&dir);
    std::fs::create_dir_all(d).unwrap();
    let (w, h) = (1920u32, 1080u32);

    // 1. composite only
    let mut g = Gpu::new(w, h).unwrap();
    let full = g.texture(TexKind::Rgba, w, h);
    let px: Vec<u8> = (0..w * h)
        .flat_map(|i| [(i % 251) as u8, (i % 241) as u8, 90, 255])
        .collect();
    g.upload_rgba(&full, &px);
    let logo = g.texture(TexKind::Rgba, 512, 512);
    g.upload_rgba(&logo, &vec![200u8; 512 * 512 * 4]);
    let text = g.texture(TexKind::Rgba, 600, 140);
    g.upload_rgba(&text, &vec![255u8; 600 * 140 * 4]);
    let ops = |a: f32| {
        vec![
            Op::Draw {
                src: Src::Tex(&full),
                rect: [0.0, 0.0, w as f32, h as f32],
                tint: [1.0; 4],
                alpha: 1.0,
                black: 1.0,
                wipe: None,
                blend: Default::default(),
            },
            Op::Draw {
                src: Src::Tex(&logo),
                rect: [1300.0, 100.0, 1812.0, 612.0],
                tint: [1.0; 4],
                alpha: a,
                black: 1.0,
                wipe: None,
                blend: Default::default(),
            },
            Op::Draw {
                src: Src::Tex(&text),
                rect: [660.0, 850.0, 1260.0, 990.0],
                tint: [1.0, 0.8, 0.0, 1.0],
                alpha: 1.0,
                black: 1.0,
                wipe: None,
                blend: Default::default(),
            },
        ]
    };
    for _ in 0..10 {
        g.compose_wait([0.0, 0.0, 0.0, 1.0], &ops(0.5)).unwrap();
    }
    let n = 300;
    let t = Instant::now();
    for i in 0..n {
        g.compose_wait([0.0, 0.0, 0.0, 1.0], &ops(i as f32 / n as f32))
            .unwrap();
    }
    let per = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    println!(
        "composite+yuv+readback (waited per frame) 1080p 3 layers: {per:.3} ms/frame on {}",
        g.name
    );
    // throughput with the ring (how the renderer runs it)
    let t = Instant::now();
    let mut q = std::collections::VecDeque::new();
    let mut buf = vec![];
    for i in 0..n {
        q.push_back(
            g.compose([0.0, 0.0, 0.0, 1.0], &ops(0.5), i % kiln_seq::gpu::RING)
                .unwrap(),
        );
        if q.len() >= kiln_seq::gpu::RING {
            g.fetch(q.pop_front().unwrap(), &mut buf).unwrap();
        }
    }
    while let Some(p) = q.pop_front() {
        g.fetch(p, &mut buf).unwrap();
    }
    let per = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    println!(
        "composite pipelined (ring {}): {per:.3} ms/frame",
        kiln_seq::gpu::RING
    );
    drop(g);

    // assets
    let img = image::RgbaImage::from_fn(512, 512, |x, y| {
        image::Rgba([255, (x / 2) as u8, (y / 2) as u8, 255])
    });
    img.save(d.join("logo.png")).unwrap();
    gen(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=330:duration=11",
        d.join("music.wav").to_str().unwrap(),
    ]);
    gen(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=660:duration=6",
        "-c:a",
        "flac",
        d.join("vo.flac").to_str().unwrap(),
    ]);
    let sounds = "sound m1 file=music.wav frames=0..299 vol=0.6 fade=30\nsound v1 file=vo.flac frames=60..240 vol=60:0,90:1 pan=-0.4\n";
    let flat = format!("kiln 1\nseq fps=30 res=1920x1080\nstrip c1 color=#203050 frames=0..299 ch=1 in=black:15 out=black:15\nstrip i1 image=logo.png frames=30..270 ch=2 offset=500,-200 scale=0.5 in=wipe:20 fade_out=20\nstrip t1 text=\"KILN\" size=160 color=#ffcc00 pos=0.5,0.82 frames=15..285 ch=3 fade=12\n{sounds}");
    std::fs::write(d.join("flat.kiln"), &flat).unwrap();
    let scene = "kiln 1\nscene main\ntimeline fps=30 frames=0..299\nrender mode=fast res=1920x1080\nmat floor base=0.8,0.8,0.8 rough=0.9\nmat red base=0.8,0.05,0.05 rough=0.4\nmat glass base=1,1,1 rough=0.02 transmission=1\nmesh slab cube size=1 mat=floor\nmesh box cube size=1 mat=red\nmesh ball sphere r=0.25 mat=glass\nobj Floor mesh=slab pos=0,0,-0.05 scale=4,4,0.1\nobj Box mesh=box pos=0,0,0.25 scale=0.5,0.5,0.5\nobj Ball mesh=ball pos=0.6,0,0.25\ncam Cam lens=35 pos=0,-4,1.2 rot=80,0,0\nlight Key area power=300 pos=-1,-1,2\nclip spin\ntrack spin Box.rot linear 0:0,0,0 299:0,0,360\n";
    let edit = format!("{scene}seq fps=30 res=1920x1080\nstrip s1 scene=main frames=0..299 ch=1 in=black:15 out=black:15\nstrip i1 image=logo.png frames=30..270 ch=2 offset=500,-200 scale=0.5 in=wipe:20 fade_out=20\nstrip t1 text=\"KILN\" size=160 color=#ffcc00 pos=0.5,0.82 frames=15..285 ch=3 fade=12\n{sounds}");
    std::fs::write(d.join("scene.kiln"), &edit).unwrap();
    for (name, codec) in [
        ("flat", "h264_nvenc"),
        ("flat", "hevc_nvenc"),
        ("scene", "h264_nvenc"),
    ] {
        let o = kiln_seq::Options {
            codec: Some(codec.into()),
            spp: Some(1),
            ..Default::default()
        };
        let r = kiln_seq::render_file(
            &d.join(format!("{name}.kiln")),
            &d.join(format!("{name}_{codec}.mp4")),
            &o, &mut EditScenes::default()
        )
        .unwrap();
        println!("--- {name} {codec}\n{}", r.summary());
    }
}

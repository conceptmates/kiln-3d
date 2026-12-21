//! GPU tests: compositor pixels, and a 3-strip / 2-sound 2 s edit rendered to MP4 and checked
//! with ffprobe. They run only with `KILN_REQUIRE_GPU=1` (then a missing GPU fails); run them
//! through the GPU lock (`timed.sh`).
use kiln_ir::seq::{Blend, WipeDir};
use kiln_seq::gpu::{yuv_pixel, Gpu, Op, Src};
use kiln_seq::timeline::Wipe;
use std::path::{Path, PathBuf};
use std::process::Command;

fn required() -> bool {
    let r = std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1");
    if !r {
        eprintln!("skipped: set KILN_REQUIRE_GPU=1 (and run through timed.sh)");
    }
    r
}

fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/kiln-seq-test")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn solid(c: [f32; 4], blend: Blend) -> Op<'static> {
    Op::Draw {
        src: Src::Solid,
        rect: [0.0, 0.0, 64.0, 32.0],
        tint: c,
        alpha: 1.0,
        black: 1.0,
        wipe: None,
        blend,
    }
}

fn close(got: [f32; 3], want: [f32; 3]) -> bool {
    got.iter().zip(want).all(|(g, w)| (g - w).abs() < 4.0)
}

#[test]
fn compositor_blends_wipes_adjusts() {
    if !required() {
        return;
    }
    let mut g = Gpu::new(64, 32).expect("GPU");
    let bg = [0.0, 0.0, 0.0, 1.0];
    let px = |y: &[u8], x, yy| yuv_pixel(y, 64, 32, x, yy);
    // background only
    let f = g.compose_now(bg, &[]).unwrap();
    assert_eq!(f.len(), 64 * 32 * 3 / 2);
    assert!(close(px(&f, 5, 5), [0.0, 0.0, 0.0]), "{:?}", px(&f, 5, 5));
    // alpha over at 50%
    let mut red = solid([1.0, 0.0, 0.0, 1.0], Blend::Over);
    if let Op::Draw { alpha, .. } = &mut red {
        *alpha = 0.5;
    }
    let f = g.compose_now(bg, &[red]).unwrap();
    assert!(close(px(&f, 5, 5), [127.5, 0.0, 0.0]), "{:?}", px(&f, 5, 5));
    // add then multiply
    let f = g
        .compose_now(
            bg,
            &[
                solid([0.5, 0.5, 0.5, 1.0], Blend::Over),
                solid([0.25, 0.25, 0.25, 1.0], Blend::Add),
                solid([1.0, 0.5, 0.0, 1.0], Blend::Mul),
            ],
        )
        .unwrap();
    assert!(
        close(px(&f, 5, 5), [191.25, 95.6, 0.0]),
        "{:?}",
        px(&f, 5, 5)
    );
    // wipe right: left half shows
    let mut w = solid([1.0, 1.0, 1.0, 1.0], Blend::Over);
    if let Op::Draw { wipe, .. } = &mut w {
        *wipe = Some(Wipe {
            dir: WipeDir::Right,
            lo: 0.0,
            hi: 0.5,
        });
    }
    let f = g.compose_now(bg, &[w]).unwrap();
    assert!(close(px(&f, 4, 8), [255.0; 3]), "{:?}", px(&f, 4, 8));
    assert!(close(px(&f, 60, 8), [0.0; 3]), "{:?}", px(&f, 60, 8));
    // fade to black at 50%, then an adjustment layer desaturating fully
    let mut b = solid([1.0, 0.0, 0.0, 1.0], Blend::Over);
    if let Op::Draw { black, .. } = &mut b {
        *black = 0.5;
    }
    let f = g.compose_now(bg, &[b]).unwrap();
    assert!(close(px(&f, 5, 5), [127.5, 0.0, 0.0]), "{:?}", px(&f, 5, 5));
    let f = g
        .compose_now(
            bg,
            &[
                solid([1.0, 0.0, 0.0, 1.0], Blend::Over),
                Op::Adjust {
                    gain: 1.0,
                    lift: 0.0,
                    sat: 0.0,
                    alpha: 1.0,
                    black: 1.0,
                    wipe: None,
                },
                solid([0.0, 0.0, 1.0, 1.0], Blend::Over),
            ],
        )
        .unwrap();
    // after the adjustment the blue layer still draws on top
    assert!(close(px(&f, 5, 5), [0.0, 0.0, 255.0]), "{:?}", px(&f, 5, 5));
    let f = g
        .compose_now(
            bg,
            &[
                solid([1.0, 0.0, 0.0, 1.0], Blend::Over),
                Op::Adjust {
                    gain: 1.0,
                    lift: 0.0,
                    sat: 0.0,
                    alpha: 1.0,
                    black: 1.0,
                    wipe: None,
                },
            ],
        )
        .unwrap();
    let l = 0.2126 * 255.0;
    assert!(close(px(&f, 5, 5), [l, l, l]), "{:?}", px(&f, 5, 5));
}

const SCENE: &str = "kiln 1
scene main
timeline fps=30 frames=0..59
render mode=fast res=640x360
mat floor base=0.8,0.8,0.8 rough=0.9
mat red base=0.8,0.05,0.05 rough=0.4
mesh slab cube size=1 mat=floor
mesh box cube size=1 mat=red
obj Floor mesh=slab pos=0,0,-0.05 scale=4,4,0.1
obj Box mesh=box pos=0,0,0.25 scale=0.5,0.5,0.5
cam Cam lens=35 pos=0,-4,1.2 rot=80,0,0
cam Top lens=35 pos=0,0,6 rot=0,0,0
light Key area power=300 pos=-1,-1,2
clip spin
track spin Box.rot linear 0:0,0,0 59:0,0,90
";

fn ffmpeg_gen(args: &[&str]) {
    let st = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .status()
        .unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
}

fn probe(p: &Path) -> serde_json::Value {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-show_entries",
            "stream=codec_type,codec_name,width,height,nb_read_frames,sample_rate,channels,pix_fmt:stream_tags=encoder:format=duration",
            "-of",
            "json",
        ])
        .arg(p)
        .output()
        .unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn edit_with_three_strips_and_two_sounds_to_mp4() {
    if !required() {
        return;
    }
    let d = dir("edit");
    // assets: a logo PNG (image crate) and two sounds (ffmpeg sine generators)
    let logo = image::RgbaImage::from_fn(64, 64, |x, y| {
        image::Rgba([
            255,
            (x * 4) as u8,
            (y * 4) as u8,
            if (x / 8 + y / 8) % 2 == 0 { 255 } else { 128 },
        ])
    });
    logo.save(d.join("logo.png")).unwrap();
    ffmpeg_gen(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=3",
        d.join("music.wav").to_str().unwrap(),
    ]);
    ffmpeg_gen(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=880:duration=2",
        "-c:a",
        "flac",
        d.join("vo.flac").to_str().unwrap(),
    ]);
    let edit = format!(
        "{SCENE}seq res=640x360
strip s1 scene=main cam=Cam frames=0..59 ch=1 fade_out=10
strip i1 image=logo.png frames=10..50 ch=2 offset=200,-100 scale=0.3 in=wipe:8 blend=over opacity=0.9
strip t1 text=\"KILN\" size=72 color=#ffcc00 pos=0.5,0.8 frames=5..59 ch=3 fade=6
sound m1 file=music.wav frames=0..59 vol=0.6 fade_out=15
sound v1 file=vo.flac frames=20..50 vol=20:0,30:1 pan=-0.5
"
    );
    // the edit round-trips through the printer
    let doc = kiln_lang::seq::parse_doc(&edit).unwrap();
    assert_eq!(
        kiln_lang::seq::parse_doc(&kiln_lang::seq::print_doc(&doc)).unwrap(),
        doc
    );
    let f = d.join("edit.kiln");
    std::fs::write(&f, &edit).unwrap();
    let out = d.join("edit.mp4");
    let r = kiln_seq::render_file(&f, &out, &Default::default()).expect("render");
    eprintln!("{}", r.summary());
    assert_eq!(r.frames, 60);
    assert!(r.scene_gpu.is_some());
    let p = probe(&out);
    let streams = p["streams"].as_array().unwrap();
    let v = streams.iter().find(|s| s["codec_type"] == "video").unwrap();
    let a = streams
        .iter()
        .find(|s| s["codec_type"] == "audio")
        .expect("audio stream");
    let enc = if cfg!(target_os = "macos") {
        "h264_videotoolbox"
    } else {
        "h264_nvenc"
    };
    assert_eq!(v["codec_name"], "h264");
    assert_eq!(
        (v["width"].as_u64(), v["height"].as_u64()),
        (Some(640), Some(360))
    );
    assert_eq!(v["nb_read_frames"], "60");
    assert_eq!(v["pix_fmt"], "yuv420p");
    assert!(
        v["tags"]["encoder"].as_str().unwrap_or("").contains(enc),
        "encoder {:?}",
        v["tags"]
    );
    assert_eq!(a["codec_name"], "aac");
    assert_eq!(a["sample_rate"], "48000");
    assert_eq!(a["channels"], 2);
    let dur: f64 = p["format"]["duration"].as_str().unwrap().parse().unwrap();
    assert!((dur - 2.0).abs() < 0.1, "duration {dur}");

    // frame checks: the decoded frame 30 has the yellow text near the bottom centre
    let png = d.join("f30.png");
    ffmpeg_gen(&[
        "-i",
        out.to_str().unwrap(),
        "-vf",
        "select=eq(n\\,30)",
        "-frames:v",
        "1",
        png.to_str().unwrap(),
    ]);
    let img = image::open(&png).unwrap().to_rgb8();
    let yellow = (0..640)
        .flat_map(|x| (270..310).map(move |y| (x, y)))
        .filter(|(x, y)| {
            let p = img.get_pixel(*x, *y);
            p[0] > 200 && p[1] > 150 && p[2] < 90
        })
        .count();
    assert!(yellow > 300, "text pixels {yellow}");
    // the opus variant muxes too
    let out2 = d.join("edit_opus.mp4");
    let o = kiln_seq::Options {
        audio: kiln_seq::encode::AudioCodec::Opus,
        frames: Some([0, 14]),
        ..Default::default()
    };
    kiln_seq::render_file(&f, &out2, &o).expect("opus render");
    let p = probe(&out2);
    let a = p["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["codec_type"] == "audio")
        .cloned()
        .unwrap();
    assert_eq!(a["codec_name"], "opus");
}

#[test]
fn cpu_codecs_are_refused() {
    let d = dir("refuse");
    let f = d.join("a.kiln");
    std::fs::write(&f, "kiln 1\nstrip c color=#ff0000 frames=0..3 ch=1\n").unwrap();
    let o = kiln_seq::Options {
        codec: Some("libx264".into()),
        ..Default::default()
    };
    let e = kiln_seq::render_file(&f, &d.join("a.mp4"), &o).unwrap_err();
    assert_eq!(e.code, "E_CODEC");
    assert!(!d.join("a.mp4").exists());
}

#[test]
fn finishing_graph_runs_on_the_composited_frame() {
    if !required() {
        return;
    }
    let mut g = Gpu::new(64, 32).expect("GPU");
    let bg = [0.0, 0.0, 0.0, 1.0];
    let grey = solid([0.5, 0.5, 0.5, 1.0], Blend::Over);
    // screen-blend at 0.4 a curve-crushed copy (ffmpeg-style face glow), and an invert, on the frame
    let glow = kiln_comp::Graph::parse(
        "comp c curves c=0:0,0.5:0,1:1\ncomp b blur size=4,4 type=gauss\ncomp g mix in=render b=b fac=0.4 blend=screen",
    )
    .unwrap();
    g.set_post(glow).unwrap();
    let f = g.compose_now(bg, &[grey]).unwrap();
    // the curve maps 0.5 to 0: screen with black leaves the frame as it was
    let p = yuv_pixel(&f, 64, 32, 30, 16);
    assert!(close(p, [127.5; 3]), "{p:?}");
    let inv = kiln_comp::Graph::parse("comp inv mix in=render b=1 fac=1 blend=difference").unwrap();
    g.set_post(inv).unwrap();
    let f = g
        .compose_now(bg, &[solid([0.25, 0.25, 0.25, 1.0], Blend::Over)])
        .unwrap();
    let p = yuv_pixel(&f, 64, 32, 30, 16);
    assert!(close(p, [191.25; 3]), "{p:?}");
    // graphs that do not validate (here: a node name used twice) are refused up front
    let mut bad = kiln_comp::Graph::parse("comp x mix in=render").unwrap();
    bad.nodes.push(bad.nodes[0].clone());
    assert!(g.set_post(bad).is_err());
}

//! GPU tests: compositor pixels, and a 3-strip / 2-sound 2 s edit rendered to MP4 and checked
//! with ffprobe. They run only with `KILN_REQUIRE_GPU=1` (then a missing GPU fails); run them
//! on an otherwise idle GPU.
use kiln_ir::seq::{Blend, WipeDir};
use kiln_mcp::gpu::EditScenes;
use kiln_seq::gpu::{yuv_pixel, Gpu, Op, Src};
use kiln_seq::timeline::Wipe;
use std::path::{Path, PathBuf};
use std::process::Command;

fn required() -> bool {
    let r = std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1");
    if !r {
        kiln_skip::skip("set KILN_REQUIRE_GPU=1");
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
    let r = kiln_seq::render_file(&f, &out, &Default::default(), &mut EditScenes::default())
        .expect("render");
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
    kiln_seq::render_file(&f, &out2, &o, &mut EditScenes::default()).expect("opus render");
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

/// An edit that breaks off leaves the film that was there, and nothing else.
#[test]
fn a_film_has_its_name_only_when_it_is_whole() {
    if !required() {
        return;
    }
    struct Breaks;
    impl kiln_seq::SceneRender for Breaks {
        fn load(&mut self, _: &kiln_ir::Scene, _: &Path, _: [u32; 2], _: &kiln_seq::Options) -> kiln_seq::Result<usize> {
            Ok(0)
        }
        fn picture(&mut self, _: usize, _: f64, _: f64, _: bool) -> kiln_seq::Result<kiln_seq::scenes::Picture> {
            Err(kiln_seq::Error::new("E_TEST", "no picture", ""))
        }
    }
    let d = dir("whole");
    let out = d.join("a.mp4");
    std::fs::write(&out, "old").unwrap();
    let film = |strips: &str| {
        let doc = kiln_lang::seq::parse_doc(&format!("{SCENE}seq res=640x360\n{strips}")).unwrap();
        kiln_seq::render(&doc, &d, &out, &Default::default(), &mut Breaks)
    };
    let red = "strip c color=1,0,0 frames=0..9 ch=1\n";
    let e = film(&format!("{red}strip s scene=main cam=Cam frames=10..19 ch=1\n")).unwrap_err();
    assert_eq!(e.code, "E_TEST");
    assert_eq!(std::fs::read(&out).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
    film(red).unwrap();
    assert_eq!(probe(&out)["streams"][0]["nb_read_frames"], "10");
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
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
    let e =
        kiln_seq::render_file(&f, &d.join("a.mp4"), &o, &mut EditScenes::default()).unwrap_err();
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
    g.set_post(glow, false).unwrap();
    let f = g.compose_now(bg, &[grey]).unwrap();
    // the curve maps 0.5 to 0: screen with black leaves the frame as it was
    let p = yuv_pixel(&f, 64, 32, 30, 16);
    assert!(close(p, [127.5; 3]), "{p:?}");
    let inv = kiln_comp::Graph::parse("comp inv mix in=render b=1 fac=1 blend=difference").unwrap();
    g.set_post(inv, false).unwrap();
    let f = g
        .compose_now(bg, &[solid([0.25, 0.25, 0.25, 1.0], Blend::Over)])
        .unwrap();
    let p = yuv_pixel(&f, 64, 32, 30, 16);
    assert!(close(p, [191.25; 3]), "{p:?}");
    // graphs that do not validate (here: a node name used twice) are refused up front
    let mut bad = kiln_comp::Graph::parse("comp x mix in=render").unwrap();
    bad.nodes.push(bad.nodes[0].clone());
    assert!(g.set_post(bad, false).is_err());
}

/// `kiln seq render frames/ out.mp4 --finish shot.kiln`: grain, vignette and a flare on finished frames.
#[test]
fn finish_on_a_frame_folder() {
    if !required() {
        return;
    }
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("finish");
    let frames = dir.join("frames");
    std::fs::create_dir_all(&frames).unwrap();
    for i in 1..=4 {
        image::RgbImage::from_pixel(320, 180, image::Rgb([120, 120, 120]))
            .save(frames.join(format!("f_{i:04}.png")))
            .unwrap();
    }
    // The sun is 3 degrees up, straight ahead; from frame 2 (the third image) a wall stands in front of it.
    let scene = "kiln 1\nscene shot\ntimeline fps=30 frames=0..3\nmat m base=0.5,0.5,0.5\nmesh c cube mat=m\n\
        cam Cam lens=35 pos=0,-4,1.2 rot=80,0,0\nlight Sun sun strength=2 rot=-87,0,0\n\
        obj Wall mesh=c pos=50,2,4 scale=8,0.2,8\nclip go\ntrack go Wall.pos step 0:50,2,4 2:0,2,4\n";
    let doc = kiln_seq::frames_doc(&frames).unwrap();
    let run = |comp: &str| {
        let file = dir.join("shot.kiln");
        std::fs::write(&file, format!("{scene}{comp}\n")).unwrap();
        let a: Vec<String> = ["f", "o.mp4", "--finish", &file.to_string_lossy()]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (_, _, o) = kiln_seq::cli::parse_render(&a).unwrap();
        kiln_seq::stills(
            &doc,
            std::path::Path::new("."),
            &[1, 2, 3, 4],
            &o,
            &mut kiln_seq::NoScenes,
        )
        .unwrap()
    };
    let same = |a: &kiln_seq::Still, b: &kiln_seq::Still, by: u8| {
        a.rgb.iter().zip(&b.rgb).all(|(x, y)| x.abs_diff(*y) <= by)
    };
    let plain = run("comp n exposure ev=0");
    assert_eq!((plain[0].w, plain[0].h), (320, 180));
    assert!(
        plain[0].rgb.iter().all(|v| v.abs_diff(120) <= 1),
        "decode and encode cancel"
    );
    // One stop down is half the light: 120 -> 0.1878 -> 0.0939 -> 87.
    assert!(run("comp n exposure ev=-1")[0]
        .rgb
        .iter()
        .all(|v| v.abs_diff(87) <= 1));
    let grain = run("comp g grain amount=0.5 size=8");
    assert!(
        !same(&grain[0], &grain[1], 2),
        "every frame has its own grain"
    );
    assert_eq!(
        grain,
        run("comp g grain amount=0.5 size=8"),
        "and the same one again"
    );
    let flare = run("comp f flare light=Sun strength=0.8");
    for i in 0..4 {
        assert_eq!(
            same(&flare[i], &plain[i], 1),
            i >= 2,
            "frame {i}: the wall hides the flare from the third image on"
        );
    }
}

/// Mean of the picture's green channel.
fn mean(s: &kiln_seq::Still) -> f64 {
    let n = s.rgb.len() / 3;
    s.rgb.chunks(3).map(|p| p[1] as f64).sum::<f64>() / n as f64
}

fn seq_stills(
    d: &Path,
    text: &str,
    frames: &[i32],
    opts: &kiln_seq::Options,
) -> Vec<kiln_seq::Still> {
    let doc = kiln_lang::seq::parse_doc(text).unwrap();
    kiln_seq::stills(&doc, d, frames, opts, &mut EditScenes::default()).expect("stills")
}

/// A movie whose frame `k` is told by its brightness, played backwards, with keys and past its end.
#[test]
fn movie_time_shows_the_right_frames() {
    if !required() {
        return;
    }
    let d = dir("movie_time");
    let lum = |k: i32| 20.0 + 2.0 * k as f64;
    ffmpeg_gen(&[
        "-f",
        "lavfi",
        "-i",
        "color=black:s=128x72:r=30:d=3.334,format=gray,geq=lum='20+2*N':cb=128:cr=128",
        "-frames:v",
        "100",
        "-pix_fmt",
        "yuv420p",
        "-color_range",
        "pc",
        "-c:v",
        "libx264",
        "-qp",
        "4",
        "-g",
        "30",
        d.join("m.mp4").to_str().unwrap(),
    ]);
    let run = |time: &str, frames: &[i32]| -> Vec<f64> {
        let t = format!("kiln 1\nseq fps=30 res=128x72\nstrip a movie=m.mp4 {time}\n");
        seq_stills(&d, &t, frames, &Default::default())
            .iter()
            .map(mean)
            .collect()
    };
    // plain playback gives the brightness of every frame as this pipeline shows it
    let all: Vec<i32> = (1..=100).collect();
    let fwd = run("frames=1..100", &all);
    assert!(
        fwd.windows(2).all(|w| w[1] > w[0] + 1.0),
        "every frame differs"
    );
    assert!((fwd[99] - fwd[0]) > 0.8 * (lum(99) - lum(0)));
    let same = |got: &[f64], want: &dyn Fn(usize) -> usize, what: &str| {
        for (i, g) in got.iter().enumerate() {
            let w = fwd[want(i)];
            assert!((g - w).abs() < 0.6, "{what} at {i}: {g} instead of {w}");
        }
    };
    same(
        &run("frames=1..100 reverse=1", &all),
        &|i| 99 - i,
        "reverse",
    );
    // one straight jump into the middle, then back
    same(
        &run("frames=1..100 reverse=1", &[40, 41, 42, 43]),
        &|i| 60 - i,
        "reverse from the middle",
    );
    same(
        &run("frames=1..100 time=1:0,31:30,61:30,91:0", &all),
        &|i| [i, 30, 90usize.saturating_sub(i)][usize::from(i > 30) + usize::from(i > 60)],
        "time keys",
    );
    // beyond the end the last frame holds, also when the clip starts there
    same(
        &run("frames=1..20 trim=95", &all[..20]),
        &|i| (95 + i).min(99),
        "past the end",
    );
    same(
        &run("frames=1..20 trim=150", &all[..3]),
        &|_| 99,
        "all past the end",
    );
    same(
        &run("frames=1..120 reverse=1", &all),
        &|i| (119 - i).min(99),
        "reverse from past the end",
    );
}

/// A bar that moves 31 px per frame: the blur's length follows the speed of the strip.
#[test]
fn motion_blur_follows_the_slowed_time() {
    if !required() {
        return;
    }
    let d = dir("ramp");
    let scene = "kiln 1
scene main
timeline fps=30 frames=0..60
render mode=fast res=640x360 shutter=0.5
mat glow base=0,0,0 emit=1,1,1 rough=1
mesh bar cube size=1 mat=glow
obj Bar mesh=bar pos=0,0,0 scale=0.05,0.05,3
cam Cam lens=35 pos=0,-4,0 rot=90,0,0
clip slide
track slide Bar.pos linear 0:-6,0,0 60:6,0,0
";
    std::fs::write(d.join("s.kiln"), scene).unwrap();
    let opts = kiln_seq::Options {
        spp: Some(32),
        ..Default::default()
    };
    // width of what is brighter than the background in the middle row
    let width = |s: &kiln_seq::Still| {
        let y = (s.h / 2 * s.w) as usize;
        let row: Vec<u8> = (0..s.w as usize).map(|x| s.rgb[3 * (y + x) + 1]).collect();
        let bg = row.iter().copied().min().unwrap_or(0);
        row.iter().filter(|v| **v > bg + 5).count() as f64
    };
    let run = |time: &str, f: i32| {
        let t =
            format!("kiln 1\nseq fps=30 res=640x360\nstrip a scene=s.kiln frames=0..60 {time}\n");
        seq_stills(&d, &t, &[f], &opts).remove(0)
    };
    // all of these show source frame 30
    let still = width(&run("time=30", 10));
    let w: Vec<f64> = [
        "speed=1",
        "speed=2",
        "speed=0:4",
        "speed=0.5",
        "trim=15 speed=0:0.25",
        "reverse=1",
    ]
    .iter()
    .zip([30, 15, 7, 60, 60, 30])
    .map(|(t, f)| width(&run(t, f)) - still)
    .collect();
    eprintln!("bar {still} px; blur at speed 1, 2, 4, 0.5, 0.25, -1: {w:?}");
    // speed 1: 12 m in 60 frames = 31 px per frame, half of it open
    let one = w[0];
    assert!((one - 15.5).abs() < 3.0, "{one}");
    for (got, k) in w.iter().zip([1.0, 2.0, 4.0, 0.5, 0.25, 1.0]) {
        assert!((got - 15.5 * k).abs() <= 3.0, "speed {k}: {got} px");
    }
}

/// A phone films upright with a wide picture and a note to turn it: the picture stands upright and whole.
#[test]
fn an_upright_phone_film_is_upright() {
    if !required() {
        return;
    }
    let d = dir("upright");
    let (wide, up) = (d.join("wide.mp4"), d.join("up.mp4"));
    // left half red, right half blue, turned by a quarter
    ffmpeg_gen(&[
        "-f",
        "lavfi",
        "-i",
        "color=red:s=64x64:r=30:d=0.4,pad=128:64:0:0:blue",
        "-c:v",
        "mpeg4",
        "-q:v",
        "2",
        wide.to_str().unwrap(),
    ]);
    ffmpeg_gen(&[
        "-display_rotation",
        "90",
        "-i",
        wide.to_str().unwrap(),
        "-c",
        "copy",
        up.to_str().unwrap(),
    ]);
    let t = "kiln 1\nseq fps=30 res=64x128\nstrip a movie=up.mp4 frames=1..10\n";
    let st = seq_stills(&d, t, &[5], &Default::default());
    let s = &st[0];
    let at = |x: u32, y: u32| {
        let i = ((y * s.w + x) * 3) as usize;
        [s.rgb[i], s.rgb[i + 1], s.rgb[i + 2]]
    };
    let is = |c: [u8; 3], red: bool| match red {
        true => c[0] > 180 && c[2] < 70,
        false => c[2] > 180 && c[0] < 70,
    };
    for x in [6, 32, 58] {
        let (top, foot) = (at(x, 24), at(x, 104));
        let red = is(top, true);
        assert!(
            is(top, red) && is(foot, !red),
            "x={x}: {top:?} over {foot:?}"
        );
    }
}

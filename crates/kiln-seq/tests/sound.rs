//! Sound from motion, loudness and true peak: against exact values and against ffmpeg's EBU R128 meter. No GPU, except
//! the export test.
use kiln_mcp::gpu::EditScenes;
use kiln_ir::seq::{Drive, Motion};
use kiln_seq::{audio, master, motion};
use std::path::{Path, PathBuf};
use std::process::Command;

const RATE: f64 = 48_000.0;

fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/kiln-seq-test")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn wav(d: &Path, name: &str, x: Vec<f32>) -> PathBuf {
    let p = d.join(name);
    let m = audio::Mix {
        samples: x,
        ..Default::default()
    };
    audio::write_wav(&p, &m).unwrap();
    p
}

fn tone(hz: f64, amp: f64, secs: f64) -> Vec<f32> {
    (0..(RATE * secs) as usize)
        .flat_map(|i| [((std::f64::consts::TAU * hz * i as f64 / RATE).sin() * amp) as f32; 2])
        .collect()
}

/// Loudness and true peak as ffmpeg measures them.
fn ffmpeg_r128(p: &Path) -> master::Loudness {
    let o = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(p)
        .args(["-af", "ebur128=peak=true", "-f", "null", "-"])
        .output()
        .unwrap();
    let t = String::from_utf8_lossy(&o.stderr).to_string();
    let t = &t[t.rfind("Summary:").expect("ebur128 summary")..];
    let num = |k: &str| -> f64 {
        let l = t.lines().find(|l| l.trim().starts_with(k)).unwrap();
        l.split_whitespace().nth(1).unwrap().parse().unwrap()
    };
    master::Loudness {
        lufs: num("I:"),
        peak: num("Peak:"),
    }
}

/// A made-up mix: noise bursts, a low tone and a rising one, quiet and loud parts.
fn busy(secs: f64) -> Vec<f32> {
    let mut r = 1u32;
    let mut low = 0.0;
    (0..(RATE * secs) as usize)
        .flat_map(|i| {
            let t = i as f64 / RATE;
            r = r.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (r >> 8) as f64 / 8_388_608.0 - 1.0;
            low += (n - low) * 0.3;
            let part = if t % 4.0 < 2.0 { 0.2 } else { 1.0 };
            let hit = (-(t % 0.5) * 12.0).exp();
            let l = part * (0.6 * low * hit + 0.2 * (t * 700.0).sin());
            let r = part * (0.4 * n * hit + 0.2 * (t * (900.0 + 40.0 * t)).sin());
            [l as f32, r as f32]
        })
        .collect()
}

#[test]
fn loudness_and_true_peak_agree_with_ffmpeg() {
    let d = dir("r128");
    let mut limited = busy(8.0);
    let m = master::finish(&mut limited, Some(-12.0), -1.0);
    assert!(m.peak <= -0.99 && (m.lufs + 12.0).abs() < 0.2, "{m:?}");
    for (name, mut x) in [
        ("busy.wav", busy(8.0)),
        ("tone.wav", tone(997.0, 0.5, 4.0)),
        ("bass.wav", tone(60.0, 0.5, 4.0)),
        ("high.wav", tone(9_100.0, 0.5, 4.0)),
        ("limited.wav", limited),
    ] {
        // no hard start or end: what a filter makes of those differs from meter to meter
        let n = x.len();
        for i in 0..960 {
            x[i] *= (i / 2) as f32 / 480.0;
            x[n - 1 - i] *= (i / 2) as f32 / 480.0;
        }
        let (a, b) = (master::measure(&x), ffmpeg_r128(&wav(&d, name, x)));
        eprintln!(
            "{name}: kiln {:.2} LUFS {:.2} dBTP, ffmpeg {:.1} {:.1}",
            a.lufs, a.peak, b.lufs, b.peak
        );
        // ffmpeg prints one decimal
        assert!((a.lufs - b.lufs).abs() < 0.11, "{name}: {a:?} {b:?}");
        assert!((a.peak - b.peak).abs() < 0.21, "{name}: {a:?} {b:?}");
    }
}

const SCENE: &str = "kiln 1
scene main
timeline fps=30 frames=0..60
mat red base=0.8,0.05,0.05
mesh box cube size=1 mat=red
obj Car mesh=box pos=0,0,1
obj Post mesh=box pos=5,0,0
cam Near lens=35 pos=0,-4,1 rot=90,0,0
cam Far lens=35 pos=0,-40,1 rot=90,0,0
clip drive
track drive Car.pos linear 0:0,0,1 30:3,0,1 60:3,0,7
";

fn doc(edit: &str) -> kiln_lang::seq::Doc {
    kiln_lang::seq::parse_doc(&format!("{SCENE}seq fps=30\n{edit}")).unwrap()
}

fn curve(edit: &str, what: Motion) -> motion::Curve {
    let d = doc(&format!(
        "{edit}sound a file=a.wav frames=0..120 vol_from=\"Car.{} 0:0,1:1\"\n",
        what.name()
    ));
    let l = motion::links(&d.seq, d.scene.as_ref(), Path::new("."), 30.0).unwrap();
    let drive = Drive {
        obj: "Car".into(),
        what,
        keys: vec![],
    };
    l.curve(&drive).unwrap().clone()
}

#[test]
fn motion_is_read_off_the_scene() {
    let near = |c: &motion::Curve, f: f64, want: f64| {
        assert!(
            (c.at(f) as f64 - want).abs() < 1e-2,
            "frame {f}: {} instead of {want}",
            c.at(f)
        );
    };
    // 3 m in the first second, then 6 m up in the next
    let one = "strip s scene=main cam=Near frames=0..60 ch=1\n";
    let c = curve(one, Motion::Speed);
    for (f, v) in [
        (0.0, 3.0),
        (10.0, 3.0),
        (29.0, 3.0),
        (40.5, 6.0),
        (60.0, 6.0),
        (100.0, 6.0),
    ] {
        near(&c, f, v);
    }
    let c = curve(one, Motion::Height);
    for (f, v) in [(10.0, 1.0), (45.0, 4.0), (60.0, 7.0)] {
        near(&c, f, v);
    }
    let c = curve(one, Motion::Dist);
    for (f, v) in [(0.0, 4.0), (30.0, 5.0)] {
        near(&c, f, v);
    }
    // half the speed on screen is half the speed; a hold is 0; backwards is as fast
    let c = curve(
        "strip s scene=main cam=Near frames=0..120 ch=1 speed=0.5\n",
        Motion::Speed,
    );
    near(&c, 20.0, 1.5);
    near(&c, 100.0, 3.0);
    let c = curve(
        "strip s scene=main cam=Near frames=0..60 ch=1 time=0:0,20:20,40:20,60:0\n",
        Motion::Speed,
    );
    near(&c, 10.0, 3.0);
    near(&c, 30.0, 0.0);
    near(&c, 50.0, 3.0);
    // a cut to a far camera: the distance jumps with the picture
    let cut = "strip s scene=main cam=Near frames=0..20 ch=1\nstrip t scene=main cam=Far frames=10..60 ch=2 trim=10\n";
    let c = curve(cut, Motion::Dist);
    near(&c, 5.0, (16.0f64 + 0.25).sqrt());
    near(&c, 15.0, (1600.0f64 + 2.25).sqrt());
    // and the speed does not
    let c = curve(cut, Motion::Speed);
    for f in [9.0, 9.5, 10.0, 10.5] {
        near(&c, f, 3.0);
    }
}

#[test]
fn a_wrong_object_is_named() {
    for (edit, want) in [
        ("strip s scene=main frames=0..60\nsound a file=a.wav frames=0..60 vol_from=\"Bus.speed 0:0,1:1\"\n", "no object 'Bus'"),
        ("strip s color=#000 frames=0..60\nsound a file=a.wav frames=0..60 vol_from=\"Car.speed 0:0,1:1\"\n", "no scene strip"),
    ] {
        let d = doc(edit);
        let e = motion::links(&d.seq, d.scene.as_ref(), Path::new("."), 30.0).unwrap_err();
        assert!(e.msg.contains(want), "{}", e.msg);
    }
}

/// Level of `hz` in the left channel between two times.
fn level(x: &[f32], hz: f64, from: f64, to: f64) -> f64 {
    let (a, b) = ((from * RATE) as usize, (to * RATE) as usize);
    let (mut c, mut s) = (0.0, 0.0);
    for i in a..b {
        let w = std::f64::consts::TAU * hz * i as f64 / RATE;
        c += x[2 * i] as f64 * w.cos();
        s += x[2 * i] as f64 * w.sin();
    }
    (c * c + s * s).sqrt() * 2.0 / (b - a) as f64
}

#[test]
fn level_pitch_and_filter_follow_the_motion() {
    let run = |keys: &str, src: Vec<f32>| {
        let d = doc(&format!(
            "strip s scene=main cam=Near frames=0..60 ch=1\nsound a file=a.wav frames=0..59 {keys}\n"
        ));
        let l = motion::links(&d.seq, d.scene.as_ref(), Path::new("."), 30.0).unwrap();
        audio::mix(&d.seq, &[src], [0, 59], 30.0, &l).samples
    };
    // 3 m/s in the first second, 6 m/s in the next
    let x = run("vol_from=\"Car.speed 3:0.25,6:1\"", tone(500.0, 0.4, 3.0));
    assert!((level(&x, 500.0, 0.2, 0.8) - 0.1).abs() < 0.002);
    assert!((level(&x, 500.0, 1.2, 1.8) - 0.4).abs() < 0.002);
    for keep in ["", " keep_pitch=1"] {
        let x = run(
            &format!("loop=1 pitch_from=\"Car.speed 3:0.8,6:1.5\"{keep}"),
            tone(500.0, 0.4, 0.5),
        );
        assert!(
            level(&x, 400.0, 0.2, 0.8) > 0.38,
            "{keep}: {}",
            level(&x, 400.0, 0.2, 0.8)
        );
        assert!(
            level(&x, 750.0, 1.2, 1.8) > 0.38,
            "{keep}: {}",
            level(&x, 750.0, 1.2, 1.8)
        );
    }
    // 12 dB per octave: two octaves above the cutoff is -24 dB
    let x = run(
        "lowpass_from=\"Car.speed 3:1000,6:20000\"",
        tone(4000.0, 0.4, 3.0),
    );
    let db = 20.0 * (level(&x, 4000.0, 0.2, 0.8) / 0.4).log10();
    assert!((db + 24.4).abs() < 1.0, "{db}");
    assert!((level(&x, 4000.0, 1.2, 1.8) - 0.4).abs() < 0.002);
}

/// A part of an edit has the level it has in the whole.
#[test]
fn a_part_is_as_loud_as_in_the_whole() {
    let d = dir("part");
    let mut x = busy(6.0);
    for v in &mut x[..192_000] {
        *v *= 0.1;
    }
    wav(&d, "a.wav", x);
    let doc = kiln_lang::seq::parse_doc(
        "kiln 1\nseq fps=30 loudness=-16\nsound a file=a.wav frames=1..180\n",
    )
    .unwrap();
    let ff = Path::new("ffmpeg");
    let l = motion::Links::default();
    let whole = audio::mix_files(ff, &d, None, &doc.seq, [1, 180], 30.0, &l).unwrap();
    let part = audio::mix_files(ff, &d, None, &doc.seq, [16, 45], 30.0, &l).unwrap();
    assert_eq!(part.frames(), 48_000);
    assert_eq!(part.samples[..], whole.samples[2 * 24_000..2 * 72_000]);
}

/// The exported file, after AAC, is as loud as asked and stays under full scale.
#[test]
fn export_meets_loudness_and_peak() {
    if !std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") {
        return kiln_skip::skip("set KILN_REQUIRE_GPU=1");
    }
    let d = dir("loud");
    // without the top octaves, which the codecs drop
    let x = busy(8.0);
    let soft = (0..x.len()).map(|i| (0..8).filter_map(|k| x.get(i + 2 * k)).sum::<f32>() / 8.0);
    wav(&d, "a.wav", soft.collect());
    for (codec, name) in [
        (kiln_seq::encode::AudioCodec::Aac, "a.mp4"),
        (kiln_seq::encode::AudioCodec::Opus, "o.mp4"),
    ] {
        let t = "kiln 1\nseq fps=30 res=320x180 loudness=-9 peak=-1\nstrip b color=#204060 frames=1..240\nsound a file=a.wav frames=1..240\n";
        let doc = kiln_lang::seq::parse_doc(t).unwrap();
        let o = kiln_seq::Options {
            audio: codec,
            ..Default::default()
        };
        let r = kiln_seq::render(&doc, &d, &d.join(name), &o, &mut EditScenes::default()).unwrap();
        let m = ffmpeg_r128(&d.join(name));
        eprintln!(
            "{name}: {}; the file by ffmpeg {m:?}; audio {:.0} ms",
            r.summary().lines().nth(2).unwrap_or(""),
            r.audio_ms
        );
        assert!((m.lufs + 9.0).abs() < 0.3, "{m:?}");
        assert!(m.peak <= -0.99, "{m:?}");
    }
}

/// A sound at a place is heard from the camera: side, distance, a cut to another camera, the other way round behind it.
#[test]
fn a_sound_comes_from_its_place() {
    let run = |edit: &str| {
        let d = doc(edit);
        let l = motion::links(&d.seq, d.scene.as_ref(), Path::new("."), 30.0).unwrap();
        let src = vec![tone(500.0, 0.4, 3.0); d.seq.sounds.len()];
        audio::mix(&d.seq, &src, [0, 60], 30.0, &l).samples
    };
    let sides = |x: &[f32], t: f64| {
        let other: Vec<f32> = x.iter().skip(1).chain([&0.0]).copied().collect();
        [level(x, 500.0, t, t + 0.1), level(&other, 500.0, t, t + 0.1)]
    };
    let near = |a: f64, b: f64| assert!((a - b).abs() < 0.012, "{a} instead of {b}");
    let edit = "strip s scene=main cam=Near frames=0..60 ch=1\n";
    // straight ahead at 4 m, full level within 2 m: half
    let x = run(&format!("{edit}sound a file=a.wav frames=0..60 at=0,0,1\n"));
    let [l, r] = sides(&x, 0.5);
    near(l, 0.2);
    near(r, 0.2);
    // to the right, 5 m away; near=5 brings it back to full level
    let place = |p: &str, near: &str| sides(&run(&format!("{edit}sound a file=a.wav frames=0..60 at={p}{near}\n")), 0.5);
    let ([l, r], (gl, gr)) = (place("3,0,1", ""), audio::pan_gains(0.6));
    near(l, 0.4 * 0.4 * gl as f64);
    near(r, 0.4 * 0.4 * gr as f64);
    assert!(r > 1.5 * l, "{l} {r}");
    near(place("3,0,1", " near=5")[1], 0.4 * gr as f64);
    let [a, b] = place("-3,0,1", "");
    near(a, r);
    near(b, l);
    // the car drives off to the right
    let x = run(&format!("{edit}sound a file=a.wav frames=0..60 at=Car\n"));
    assert!(sides(&x, 0.02)[0] > 0.18 && sides(&x, 0.9)[0] < sides(&x, 0.9)[1] / 1.5);
    // a cut to the camera 40 m away
    let x = run(&format!("{edit}strip t scene=main cam=Far frames=30..60 ch=2\nsound a file=a.wav frames=0..60 at=0,0,1\n"));
    near(sides(&x, 0.5)[0], 0.2);
    near(sides(&x, 1.5)[0], 0.4 / 20.0);
}

/// A ball dropped from 1 m: the first hit falls where the fall says, at its speed; slow motion spreads the hits; the
/// built sound starts with the hit.
#[test]
fn physics_hits_are_heard() {
    use kiln_seq::hits;
    let d = dir("hits");
    let drop = "kiln 1\nscene drop\ntimeline fps=30 frames=0..60\nmat Steel metal=1\nmesh ball sphere r=0.1 mat=Steel\n\
        mesh slab cube size=1\nobj Ball mesh=ball pos=0,0,1.1\nobj Floor mesh=slab pos=0,0,-0.5 scale=8,8,1\n\
        cam C lens=35 pos=0,-4,1 rot=90,0,0\nbody Ball active shape=sphere bounce=0.5\nbody Floor passive\n";
    let run = |edit: &str| {
        let doc = kiln_lang::seq::parse_doc(&format!("{drop}seq fps=30\n{edit}")).unwrap();
        let s = &doc.seq.sounds[0];
        (hits::strikes(&doc.seq, s, doc.scene.as_ref(), &d), doc)
    };
    let (v, doc) = run("strip s scene=drop frames=0..60\nsound k hits=Ball frames=0..60\n");
    let v = v.unwrap();
    println!("{v:?}");
    // 1 m of fall: 0.4515 s, 4.43 m/s
    assert!((v[0].at - 13.55).abs() < 0.3 && (v[0].speed - 4.43).abs() < 0.15, "{:?}", v[0]);
    assert!(v[0].kind == "metal" && (v[0].gain[0] / v[0].gain[1] - 1.0).abs() < 0.05);
    // bounce=0.5: half the speed the second time, after 0.4515 s
    assert!((v[1].at - 27.1).abs() < 0.6 && (v[1].speed - 2.2).abs() < 0.25, "{:?}", v[1]);
    assert!(v.len() < 12 && v.windows(2).all(|w| w[0].at < w[1].at));
    let x = hits::sound(&doc.seq, &doc.seq.sounds[0], doc.scene.as_ref(), &d, 30.0, None).unwrap();
    let first = x.iter().position(|v| v.abs() > 0.01).unwrap() as f64 / 2.0 / RATE * 30.0;
    assert!((first - v[0].at).abs() < 0.05, "{first}");
    let (slow, _) = run("strip s scene=drop frames=0..120 speed=0.5\nsound k hits=* kind=wood frames=0..120\n");
    let slow = slow.unwrap();
    assert!((slow[0].at - 2.0 * v[0].at).abs() < 0.05 && slow[0].kind == "wood", "{:?}", slow[0]);
    for (edit, want) in [
        ("strip s scene=drop frames=0..60\nsound k hits=Bal frames=0..60\n", "no body 'Bal'"),
        ("strip s scene=drop frames=0..60\nsound k hits=Ball frames=0..9\n", "hits nothing"),
        ("strip s color=#000 frames=0..60\nsound k hits=Ball frames=0..60\n", "no scene strip"),
    ] {
        let e = run(edit).0.unwrap_err();
        assert!(e.msg.contains(want), "{}", e.msg);
    }
}

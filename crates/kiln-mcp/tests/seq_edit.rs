//! The video edit over MCP: `strip`/`sound` lines through `edit`, `scene`, `inspect what=seq`
//! (stub backends, no GPU), and the end-to-end MP4 through `render` (GPU and NVENC/VideoToolbox:
//! `#[ignore]`, run with `--include-ignored` through the GPU lock).
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Srv {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    id: u64,
}

impl Srv {
    fn start(dir: &Path, stub: bool) -> Srv {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kiln-mcp"));
        c.current_dir(dir)
            .env("KILN_HOME", dir.join(".kiln-home"))
            .env_remove("KILN_ENV_DIRS")
            .env_remove("KILN_MCP_LOCKS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if stub {
            c.env("KILN_MCP_BACKEND", "stub");
        } else {
            c.env_remove("KILN_MCP_BACKEND");
        }
        let mut child = c.spawn().expect("spawn kiln-mcp");
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut s = Srv {
            child,
            stdin,
            out,
            id: 0,
        };
        s.rpc(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}),
        );
        s.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        s
    }

    fn send(&mut self, line: &str) {
        self.stdin.write_all(line.as_bytes()).unwrap();
        self.stdin.write_all(b"\n").unwrap();
        self.stdin.flush().unwrap();
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(
            &json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
                .to_string(),
        );
        let mut s = String::new();
        self.out.read_line(&mut s).unwrap();
        serde_json::from_str(&s).unwrap()
    }

    fn call(&mut self, tool: &str, args: Value) -> (String, bool) {
        let r = self.rpc("tools/call", json!({"name": tool, "arguments": args}));
        let res = &r["result"];
        (
            res["content"][0]["text"].as_str().unwrap_or("").to_string(),
            res["isError"].as_bool().unwrap_or(false),
        )
    }

    fn ok(&mut self, tool: &str, args: Value) -> String {
        let (t, err) = self.call(tool, args.clone());
        assert!(!err, "{tool} {args}: {t}");
        t
    }
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 48 kHz stereo 16-bit WAV: 220 + 330 Hz sines and a little noise, peak about `amp`.
fn music(p: &Path, secs: f64, amp: f64) {
    let rate = 48_000u32;
    let n = (secs * rate as f64) as u32;
    let mut b = Vec::with_capacity(44 + n as usize * 4);
    let data = n * 4;
    b.extend_from_slice(b"RIFF");
    b.extend((36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend((rate * 4).to_le_bytes());
    b.extend(4u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend(data.to_le_bytes());
    let mut seed = 1u32;
    for i in 0..n {
        let t = i as f64 / rate as f64;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = (seed >> 8) as f64 / (1u32 << 24) as f64 * 2.0 - 1.0;
        let v = amp
            * (0.6 * (std::f64::consts::TAU * 220.0 * t).sin()
                + 0.3 * (std::f64::consts::TAU * 330.0 * t).sin()
                + 0.1 * noise);
        let s = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
        b.extend(s.to_le_bytes());
        b.extend(s.to_le_bytes());
    }
    std::fs::write(p, b).unwrap();
}

/// The 3D scene both shots look at: a turning box on a floor, two cameras.
const SCENE: &str = "timeline fps=30 frames=1..300
world color=0.2,0.25,0.3 strength=1
mesh box cube size=1
mesh floor plane size=12
mat red base=0.8,0.12,0.1
mat grey base=0.5,0.5,0.5
obj Floor mesh=floor mat=grey
obj Box mesh=box pos=0,0,0.5 mat=red
key Box frame=1 rot=0,0,0
key Box frame=300 rot=0,0,270
cam CamB lens=35 pos=3.2,-3.2,1.6 rot=75,0,45
tex star star points=5 fill=#ffd23c fill2=#ff7a1a";

/// Edit lines, no GPU: add, set, rm, undo, items with fixes that apply, reopen from disk.
#[test]
fn seq_edit_flow() {
    let d = dir("seq_flow");
    music(&d.join("music.wav"), 1.0, 0.3);
    let mut s = Srv::start(&d, true);
    s.ok("scene", json!({"open": "edit.kiln"}));
    s.ok("edit", json!({ "kiln": SCENE }));
    let t = s.ok(
        "edit",
        json!({"kiln": "strip shotA scene=edit cam=Cam frames=1..60\nstrip shotB scene=edit cam=CamB frames=70..120\nstrip title text=KILN size=80 color=#ffcc00 pos=0.5,0.3 frames=10..50 ch=2 fade=8\nsound music file=music.wav frames=1..30"}),
    );
    assert!(t.contains("seq +shotA +shotB +title +music"), "{t}");
    // the black frames between the shots, with the fix that closes them
    assert!(t.contains("! E_SEQ_GAP: frames 61..69 are black"), "{t}");
    assert!(t.contains("strip shotA frames=1..69"), "{t}");
    let t = s.ok("edit", json!({"kiln": "strip shotA frames=1..69"}));
    assert!(
        t.starts_with("ok rev 3: seq ~shotA") && !t.contains("E_SEQ_GAP"),
        "{t}"
    );
    // set keys like an object; fade forms merge; a new type drops the old one
    let t = s.ok("edit", json!({"kiln": "strip title fade_out=20 size=100"}));
    assert!(t.contains("~title"), "{t}");
    let (sc, _) = s.call("scene", json!({"since": 3}));
    assert!(
        sc.contains("strip title text=\"KILN\" size=100 color=#ffcc00 pos=0.5,0.3 frames=10..50 ch=2 fade_in=8 fade_out=20"),
        "{sc}"
    );
    // a missing file is a hard item with a stable code; a strip under an opaque one is hidden
    let t = s.ok(
        "edit",
        json!({"kiln": "strip logo image=nope.png frames=80..100 ch=3\nstrip black color=#000000 frames=80..100 ch=4"}),
    );
    assert!(
        t.contains("! E_SEQ_FILE: strip logo: no file nope.png"),
        "{t}"
    );
    assert!(
        t.contains("! E_SEQ_HIDDEN: strip logo (ch3) is under opaque black (ch4) at every frame"),
        "{t}"
    );
    assert!(t.contains("strip logo ch=5"), "{t}");
    let i = s.ok("inspect", json!({"what": "seq"}));
    assert!(i.contains("ch1: shotA scene edit cam Cam"), "{i}");
    assert!(i.contains("sound music music.wav f1..30"), "{i}");
    let t = s.ok("edit", json!({"kiln": "rm black\nrm logo"}));
    assert!(
        t.contains("-logo -black") || t.contains("-black -logo"),
        "{t}"
    );
    // a shot past its scene's timeline holds still: shorten it (or slow it)
    let t = s.ok(
        "edit",
        json!({"kiln": "strip shotB frames=70..400 trim=50"}),
    );
    assert!(
        t.contains("! E_SEQ_RANGE: strip shotB plays scene edit f51..381"),
        "{t}"
    );
    assert!(t.contains("strip shotB frames=70..319"), "{t}");
    s.ok("edit", json!({"kiln": "strip shotB frames=70..319"}));
    let t = s.ok("edit", json!({"kiln": "undo"}));
    assert!(t.contains("undo to rev"), "{t}");
    // unknown scene and camera names are parse errors with a hint
    let (e, err) = s.call(
        "edit",
        json!({"kiln": "strip x scene=edit cam=Nope frames=1..9 ch=9"}),
    );
    assert!(
        err && e.contains("no camera 'Nope'") && e.contains("cameras: Cam"),
        "{e}"
    );
    // the file keeps the edit: a new server reads it back
    let file = std::fs::read_to_string(d.join("edit.kiln")).unwrap();
    assert!(
        file.contains("\nstrip shotA scene=edit cam=Cam frames=1..69 ch=1\n"),
        "{file}"
    );
    // the undo took back the shortening
    assert!(
        file.contains("\nstrip shotB scene=edit cam=CamB frames=70..400 ch=1 trim=50\n"),
        "{file}"
    );
    assert!(
        file.contains("\nsound music file=music.wav frames=1..30\n"),
        "{file}"
    );
    drop(s);
    let mut s2 = Srv::start(&d, true);
    let t = s2.ok("scene", json!({"open": "edit.kiln"}));
    assert!(t.contains("strip title text=\"KILN\""), "{t}");
    let i = s2.ok("inspect", json!({"what": "seq"}));
    assert!(i.starts_with("seq f1..400 @30fps"), "{i}");
    assert!(i.contains("E_SEQ_RANGE"), "{i}");
    let h = s2.ok("inspect", json!({"what": "help", "sel": "seq"}));
    assert!(
        h.contains("strip title text=") && h.contains("sound music file="),
        "{h}"
    );
    #[cfg(not(feature = "render"))]
    {
        let (e, err) = s2.call("render", json!({}));
        assert!(err && e.contains("E_NO_RENDER"), "{e}");
    }
}

#[cfg(feature = "render")]
fn ffprobe(p: &Path) -> Value {
    let o = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-show_entries"])
        .arg("stream=codec_type,codec_name,nb_read_frames,duration")
        .args(["-of", "json"])
        .arg(p)
        .output()
        .expect("ffprobe");
    serde_json::from_slice(&o.stdout).unwrap()
}

#[cfg(feature = "render")]
/// RGB24 of video frame `n` (0-based) of an MP4.
fn frame_rgb(p: &Path, n: u32, w: u32, h: u32) -> Vec<u8> {
    let o = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(p)
        .args(["-vf", &format!("select=eq(n\\,{n})"), "-frames:v", "1"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .expect("ffmpeg");
    assert_eq!(o.stdout.len(), (w * h * 3) as usize);
    o.stdout
}

#[cfg(feature = "render")]
/// Peak |sample| of an MP4's audio.
fn audio_peak(p: &Path) -> f32 {
    let o = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(p)
        .args(["-vn", "-f", "f32le", "-ac", "2", "-ar", "48000", "-"])
        .output()
        .expect("ffmpeg");
    o.stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b).abs())
        .fold(0.0, f32::max)
}

#[cfg(feature = "render")]
/// Pixels near `c` inside the box `x0,y0..x1,y1`.
fn count_near(rgb: &[u8], w: u32, b: [u32; 4], c: [i32; 3]) -> usize {
    let mut n = 0;
    for y in b[1]..b[3] {
        for x in b[0]..b[2] {
            let i = ((y * w + x) * 3) as usize;
            let d: i32 = (0..3).map(|k| (rgb[i + k] as i32 - c[k]).abs()).sum();
            if d < 60 {
                n += 1;
            }
        }
    }
    n
}

#[cfg(feature = "render")]
/// The edit: two live shots (crossfade), a title, an image, generated music.
fn edit_lines(frames: i32, w: u32, h: u32) -> String {
    let half = frames / 2;
    format!(
        "seq fps=30 res={w}x{h}
strip shotA scene=edit cam=Cam frames=1..{}
strip shotB scene=edit cam=CamB frames={}..{frames} ch=2 fade_in=10
strip title text=KILN size={} color=#ffffff pos=0.5,0.15 frames=10..{} ch=3 fade=6
strip logo image=tex/star.png frames={}..{frames} ch=4 scale=0.3 offset={},{}
sound music file=music.wav frames=1..{frames} vol=0.8 fade_out=15",
        half + 5,
        half - 4,
        h / 6,
        half - 10,
        half + 10,
        w / 3,
        -(h as i32) / 4,
    )
}

#[cfg(feature = "render")]
fn run_edit(name: &str, frames: i32, w: u32, h: u32, how: Value) -> (PathBuf, String) {
    let d = dir(name);
    music(&d.join("music.wav"), frames as f64 / 30.0 + 0.5, 0.5);
    let mut s = Srv::start(&d, false);
    s.ok("scene", json!({"open": "edit.kiln"}));
    s.ok("edit", json!({ "kiln": SCENE }));
    let t = s.ok("edit", json!({ "kiln": edit_lines(frames, w, h) }));
    assert!(!t.contains("! E_"), "a clean edit: {t}");
    let i = s.ok("inspect", json!({"what": "seq"}));
    assert!(i.contains("no black frames"), "{i}");
    let sheet = s.ok("render", json!({"mode": "fast", "inline": true}));
    assert!(
        sheet.contains("done edit sheet") && sheet.contains("+jpeg"),
        "{sheet}"
    );
    let r = s.ok("render", how);
    eprintln!("{name}: {r}");
    (d, r)
}

/// 2 scene shots + a title + an image + generated music -> one MP4 (h264 + aac): codecs,
/// duration, frame count, the title on its frame, the audio peak the reply states.
#[test]
#[ignore = "GPU + NVENC/VideoToolbox: cargo test -- --include-ignored (through the GPU lock)"]
#[cfg(feature = "render")]
fn seq_e2e_mp4() {
    let (w, h, n) = (1280u32, 720u32, 90i32);
    let (d, r) = run_edit("seq_e2e", n, w, h, json!({"spp": 8, "wait": true}));
    assert!(
        r.contains(" done ") && r.contains("h264") && r.contains("aac 48kHz stereo"),
        "{r}"
    );
    assert!(r.contains(&format!("{n}f")), "{r}");
    assert!(!r.contains("! E_"), "{r}");
    let rel = r
        .split("-> ")
        .nth(1)
        .and_then(|x| x.split(char::is_whitespace).next())
        .expect("mp4 path in the reply");
    let mp4 = d.join(rel);
    let v = ffprobe(&mp4);
    let streams = v["streams"].as_array().unwrap();
    let vid = streams.iter().find(|s| s["codec_type"] == "video").unwrap();
    let aud = streams.iter().find(|s| s["codec_type"] == "audio").unwrap();
    assert_eq!(vid["codec_name"], "h264");
    assert_eq!(aud["codec_name"], "aac");
    assert_eq!(vid["nb_read_frames"].as_str().unwrap(), n.to_string());
    let dur: f64 = vid["duration"].as_str().unwrap().parse().unwrap();
    assert!((dur - n as f64 / 30.0).abs() < 0.05, "duration {dur}");
    let adur: f64 = aud["duration"].as_str().unwrap().parse().unwrap();
    assert!((adur - dur).abs() < 0.1, "audio {adur} vs video {dur}");
    // the title: white glyphs around (0.5, 0.15) at frame 20, none at frame 70
    let tb = [w / 4, h / 40, 3 * w / 4, h / 4];
    let on = count_near(&frame_rgb(&mp4, 19, w, h), w, tb, [255, 255, 255]);
    let off = count_near(&frame_rgb(&mp4, 69, w, h), w, tb, [255, 255, 255]);
    assert!(
        on > 500 && off < 50,
        "title pixels {on} at f20, {off} at f70"
    );
    // the peak: 0.5 x 0.8 = 0.4 (-8 dBFS), as the reply says
    let p = audio_peak(&mp4);
    let db = 20.0 * p.log10();
    assert!((-9.5..-6.5).contains(&db), "decoded peak {db} dBFS");
    let said: f32 = r
        .split("audio peak ")
        .nth(1)
        .and_then(|x| x.split(' ').next())
        .and_then(|x| x.parse().ok())
        .expect("peak in the reply");
    assert!((said - db).abs() < 1.0, "reply {said} vs decoded {db}");
    // the review frame for the inline sheet came back too
    assert!(d.join(rel.replace(".mp4", "_sheet.png")).exists());
}

/// The reply that gives the time of film `id`: the first one, or, when a busy card had no frame ready by then, the
/// `wait` it asks for.
#[cfg(feature = "render")]
fn time_of(s: &mut Srv, first: &str, id: u32) -> String {
    let mut r = first.to_string();
    for _ in 0..8 {
        if !r.contains("not started yet") && (r.contains(" frames, about ") || r.contains(" done ")) {
            break;
        }
        assert!(first.contains(&format!("`wait jobs={id} timeout=60` tells how long")), "{first}");
        r = s.call("wait", json!({"jobs": id.to_string(), "timeout": 60})).0;
        println!("WAIT {r}");
    }
    r
}

/// A pt edit says how long it takes before the time is spent, a fast render of the same frames takes its place, and a
/// contact sheet of it stays quick.
#[test]
#[ignore = "GPU + NVENC/VideoToolbox: cargo test -- --include-ignored (through the GPU lock)"]
#[cfg(feature = "render")]
fn seq_pt_says_its_time_and_fast_replaces_it() {
    let d = dir("seq_pt");
    // long enough that it still runs after the first `wait` on a fast card: with 400 samples at 640x360 a Mac was through by then
    let shot = "kiln 1\nscene shot\ntimeline fps=24 frames=0..47\nrender mode=pt spp=1024 res=1280x720\n\
        mat m base=0.8,0.2,0.1\nmesh c cube size=1 mat=m\nobj Box mesh=c\ncam Cam lens=35 pos=0,-4,1.2 rot=75,0,0\n\
        light Key area power=300 size=1 pos=-1,-1,3\ntune A frames=0..5 spp=2 poses=1.5\n";
    std::fs::write(d.join("shot.kiln"), shot).unwrap();
    let edit = "kiln 1\nseq fps=24 res=1280x720\nstrip a scene=shot.kiln frames=0..47\n";
    std::fs::write(d.join("edit.kiln"), edit).unwrap();
    let mut s = Srv::start(&d, false);
    s.ok("scene", json!({"open": "edit.kiln"}));
    let r = s.ok("render", json!({"mode": "fast"}));
    assert!(r.contains("done edit sheet"), "{r}");
    let r = s.ok("render", json!({}));
    println!("PT {r}");
    assert!(r.contains(" edit kiln-seq pt ") && r.contains("\npt, 48 frames, ") && r.contains("mode=fast out="), "{r}");
    let t = time_of(&mut s, &r, 1);
    assert!(t.contains("pt, ") && t.contains(" frames, about ") && t.contains("; fast about "), "{t}");
    let r = s.ok("render", json!({"mode": "fast", "out": "renders/f.mp4"}));
    println!("FAST {r}");
    assert!(r.contains("\nstopped job 1, which rendered these frames"), "{r}");
    assert!(r.contains("\nfast, 48 frames, ") && r.contains("spp=8 is about 4 times quicker"), "{r}");
    let t = time_of(&mut s, &r, 2);
    assert!(t.contains(" done ") || t.contains("fast, ") && t.contains(" frames, about "), "{t}");
    let r = s.ok("wait", json!({"jobs": "2"}));
    assert!(r.contains(" done ") && r.contains("scene strips fast spp=32"), "{r}");
    let (r, _) = s.call("wait", json!({"jobs": "1"}));
    assert!(r.contains("job 1 failed ") && r.contains("E_STOPPED"), "{r}");
    assert!(!d.join("renders/r0_edit.mp4").exists());
    // the mode on the call wins, and so do its samples
    let r = s.ok("render", json!({"mode": "pt", "spp": 4, "frames": "0..9", "wait": true}));
    assert!(r.contains("scene strips pt spp=4, A poses=1.5; denoise "), "{r}");
}

/// `kiln tune` for an edit: its scenes are tested as the edit shows them, and the film of it has that later.
#[test]
#[ignore = "GPU + NVENC/VideoToolbox: cargo test -- --include-ignored (through the GPU lock)"]
#[cfg(feature = "render")]
fn seq_tests_without_a_film() {
    let d = dir("seq_tune");
    let shot = "kiln 1\nscene shot\ntimeline fps=24 frames=0..47\nrender mode=pt res=640x360 tune=auto\n\
        mat m base=0.8,0.2,0.1\nmesh c cube size=1 mat=m\nobj Box mesh=c\ncam Cam lens=35 pos=0,-4,1.2 rot=75,0,0\n\
        light Key area power=300 size=1 pos=-1,-1,3\nclip go\ntrack go Box.rot linear 0:0,0,0 47:0,0,90\n";
    std::fs::write(d.join("shot.kiln"), shot).unwrap();
    let edit = "kiln 1\nseq fps=24 res=640x360\nstrip a scene=shot.kiln cam=Cam frames=0..23\n";
    std::fs::write(d.join("edit.kiln"), edit).unwrap();
    let mut s = Srv::start(&d, false);
    s.ok("scene", json!({"open": "edit.kiln"}));
    let r = s.ok("render", json!({"tune": "only", "wait": true}));
    println!("TESTS {r}");
    assert!(r.contains(" done ") && r.contains(" tests of edit 24f 640x360") && r.contains("\nshot.kiln cam=Cam: "), "{r}");
    assert!(!d.join("renders").exists() && !d.join("edit.tune").exists());
    if r.contains("only films with denoise=oidn are tested") {
        kiln_skip::skip("Open Image Denoise is not here");
        return;
    }
    let book = std::fs::read_to_string(d.join("shot.tune")).unwrap();
    assert!(book.contains("\nfilm frames=0..23 640x360 24fps ") && book.contains(" cam=Cam"), "{book}");
    let r = s.ok("render", json!({"tune": "only", "wait": true}));
    assert!(r.contains("\nshot.kiln cam=Cam: ") && std::fs::read_to_string(d.join("shot.tune")).unwrap() == book, "{r}");
    let r = s.ok("render", json!({"out": "a.mp4", "wait": true}));
    println!("FILM {r}");
    assert!(d.join("a.mp4").exists() && std::fs::read_to_string(d.join("shot.tune")).unwrap() == book, "{r}");
}

/// 10 s 1080p with 2 live scene shots: wall time and fps (prints the reply).
#[test]
#[ignore = "GPU timing: cargo test -- --include-ignored seq_timing (through the GPU lock)"]
#[cfg(feature = "render")]
fn seq_timing_10s_1080p() {
    let (d, r) = run_edit(
        "seq_timing",
        300,
        1920,
        1080,
        json!({"mode": "fast", "out": "renders/fast.mp4", "wait": true}),
    );
    assert!(r.contains("300f") && r.contains("1920x1080"), "{r}");
    println!("TIMING final {r}");
    // a draft: scene strips at 1 sample
    let mut s = Srv::start(&d, false);
    s.ok("scene", json!({"open": "edit.kiln"}));
    let r = s.ok(
        "render",
        json!({"mode": "fast", "spp": 1, "out": "renders/draft.mp4", "wait": true}),
    );
    assert!(r.contains("300f") && r.contains("spp=1"), "{r}");
    println!("TIMING draft {r}");
}

/// An 8-bit PNG: `rgba` = 4 channels, else 3 (no alpha channel).
fn png_file(p: &Path, w: u32, h: u32, rgba: bool, px: impl Fn(u32, u32) -> [u8; 4]) {
    let mut data = vec![];
    for y in 0..h {
        for x in 0..w {
            let c = px(x, y);
            data.extend_from_slice(if rgba { &c[..] } else { &c[..3] });
        }
    }
    let f = std::fs::File::create(p).unwrap();
    let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h);
    e.set_color(if rgba {
        png::ColorType::Rgba
    } else {
        png::ColorType::Rgb
    });
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(&data).unwrap();
}

#[test]
fn seq_checks_fps_and_image_alpha() {
    let d = dir("seq-fps-alpha");
    std::fs::write(
        d.join("e.kiln"),
        "kiln 1\nscene fpsx\ntimeline fps=24 frames=1..100\nmesh box cube size=1\nobj Box mesh=box\ncam Cam pos=0,-5,1 rot=80,0,0\n",
    )
    .unwrap();
    png_file(&d.join("full.png"), 64, 36, false, |_, _| {
        [20, 120, 200, 255]
    });
    png_file(&d.join("narrow.png"), 48, 36, false, |_, _| {
        [20, 120, 200, 255]
    });
    png_file(&d.join("alpha.png"), 64, 36, true, |x, _| {
        [20, 120, 200, if x < 32 { 0 } else { 255 }]
    });
    let mut s = Srv::start(&d, true);
    s.ok("scene", json!({"open": "e.kiln"}));
    // a 24 fps scene in a 30 fps edit plays 1.25x fast frame for frame: speed=0.8 keeps real time
    let t = s.ok(
        "edit",
        json!({"kiln": "seq fps=30 res=64x36\nstrip shot scene=fpsx frames=1..40"}),
    );
    assert!(t.contains("E_SEQ_FPS") && t.contains("1.25x fast"), "{t}");
    assert!(t.contains("strip shot speed=0.8"), "{t}");
    s.ok("edit", json!({"kiln": "strip shot speed=0.8"}));
    let i = s.ok("inspect", json!({"what": "seq"}));
    assert!(!i.contains("E_SEQ_FPS"), "{i}");

    // an opaque image that fills the frame hides the strip under it
    s.ok(
        "edit",
        json!({"kiln": "strip bg color=#ff0000 frames=41..80\nstrip pic image=full.png frames=41..80 ch=3"}),
    );
    let i = s.ok("inspect", json!({"what": "seq"}));
    assert!(
        i.contains("E_SEQ_HIDDEN") && i.contains("strip bg (ch1) is under opaque pic (ch3)"),
        "{i}"
    );
    // see-through pixels: not hidden
    s.ok("edit", json!({"kiln": "strip pic image=alpha.png"}));
    let i = s.ok("inspect", json!({"what": "seq"}));
    assert!(!i.contains("E_SEQ_HIDDEN"), "{i}");
    // 4:3 in 16:9 fits with bars at the sides: not hidden; scaled up to fill: hidden
    s.ok("edit", json!({"kiln": "strip pic image=narrow.png"}));
    let i = s.ok("inspect", json!({"what": "seq"}));
    assert!(!i.contains("E_SEQ_HIDDEN"), "{i}");
    s.ok("edit", json!({"kiln": "strip pic scale=1.4"}));
    let i = s.ok("inspect", json!({"what": "seq"}));
    assert!(i.contains("E_SEQ_HIDDEN"), "{i}");
}

/// Contrast is read against the background right behind each part of a title, and `wait` shows
/// a sequence job's frames as they encode.
#[test]
#[ignore = "GPU + NVENC/VideoToolbox: cargo test --features render -- --include-ignored"]
#[cfg(feature = "render")]
fn seq_local_contrast_and_progress() {
    let d = dir("seq-local");
    std::fs::write(d.join("e.kiln"), "kiln 1\n").unwrap();
    // left half white, right half mid grey
    png_file(&d.join("split.png"), 640, 360, false, |x, _| {
        if x < 320 {
            [255, 255, 255, 255]
        } else {
            [128, 128, 128, 255]
        }
    });
    let mut s = Srv::start(&d, false);
    s.ok("scene", json!({"open": "e.kiln"}));
    s.ok(
        "edit",
        json!({"kiln": "seq fps=30 res=640x360\nstrip bg image=split.png frames=1..300\nstrip title text=\"WIDE TITLE OVER BOTH\" size=48 color=#ffffff pos=0.5,0.5 frames=1..300 ch=2"}),
    );
    let t = s.ok("render", json!({"mode": "fast", "frames": "30"}));
    assert!(t.contains("E_TEXT_CONTRAST"), "{t}");
    assert!(
        t.contains("% of its width") && t.contains("strip title color=#000000"),
        "{t}"
    );

    // progress: poll the job while it runs
    let t = s.ok("render", json!({"res": "1280x720", "out": "renders/p.mp4"}));
    let id: u32 = t
        .split_whitespace()
        .nth(1)
        .and_then(|x| x.parse().ok())
        .unwrap_or_else(|| panic!("{t}"));
    let mut seen = vec![];
    for _ in 0..600 {
        let w = s.ok("wait", json!({"jobs": id.to_string(), "timeout": 0}));
        if let Some(i) = w.find("running ") {
            let k: usize = w[i + 8..]
                .split('/')
                .next()
                .and_then(|x| x.parse().ok())
                .unwrap_or(0);
            seen.push(k);
        }
        if w.contains(" done ") || w.contains(" failed ") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(seen.iter().any(|k| *k > 0 && *k < 300), "{seen:?}");
}

/// `render finish=`: a finishing look on an edit; a scene has its own comp lines, and a bad file is an error at once.
#[test]
#[cfg(feature = "render")]
fn finish_is_checked_before_the_gpu() {
    let d = dir("seq_finish");
    std::fs::write(d.join("look.kiln"), "comp corners vignette amount=0.2\n").unwrap();
    std::fs::write(d.join("empty.kiln"), "kiln 1\nscene s\n").unwrap();
    let mut s = Srv::start(&d, true);
    s.ok("scene", json!({"open": "a.kiln"}));
    let (t, err) = s.call("render", json!({"finish": "look.kiln"}));
    assert!(err && t.contains("finish= is for a video edit"), "{t}");
    s.ok("edit", json!({"kiln": "seq fps=30 res=320x180\nstrip c color=#808080 frames=1..4"}));
    for (f, want) in [("nope.kiln", "E_FILE"), ("empty.kiln", "no comp lines")] {
        let (t, err) = s.call("render", json!({"finish": f}));
        assert!(err && t.contains(want), "{t}");
    }
}

/// The look reaches the frames: a vignette darkens the corner and not the centre, in the sheet and in the MP4.
#[test]
#[ignore = "GPU + NVENC/VideoToolbox: cargo test -- --include-ignored (through the GPU lock)"]
#[cfg(feature = "render")]
fn finish_on_an_edit() {
    let (w, h) = (640u32, 360u32);
    let d = dir("seq_finish_gpu");
    std::fs::write(d.join("look.kiln"), "comp glow halation\ncomp corners vignette amount=0.6\n").unwrap();
    let mut s = Srv::start(&d, false);
    s.ok("scene", json!({"open": "a.kiln"}));
    s.ok("edit", json!({"kiln": format!("seq fps=30 res={w}x{h}\nstrip c color=#808080 frames=1..8")}));
    let t = s.ok("render", json!({"finish": "look.kiln", "frames": "1", "out": "one.png"}));
    assert!(t.contains("done edit sheet") && t.contains("! comp glow does nothing here"), "{t}");
    let t = s.ok("render", json!({"finish": "look.kiln", "out": "e.mp4", "wait": true}));
    let rgb = frame_rgb(&d.join("e.mp4"), 3, w, h);
    let at = |x: u32, y: u32| rgb[((y * w + x) * 3) as usize] as i32;
    assert!((at(w / 2, h / 2) - 128).abs() < 6, "{t}: centre {}", at(w / 2, h / 2));
    assert!(at(2, 2) < 100, "corner {}", at(2, 2));
}

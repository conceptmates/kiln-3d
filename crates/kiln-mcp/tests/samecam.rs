// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `cam <name> like=<photo or film>`: the camera of the scene goes to where the real one stood. The scene is drawn by rays on the
//! processor, and the "real" pictures are the same yard seen by another camera.
use kiln_io::glb::Assets;
use kiln_ir::math::{mat4_point, Mat4};
use kiln_ir::{Kind, ObjKind, Scene};
use kiln_mcp::backend::{BackendError, Between, FrameReq, NativeMode, RenderBackend};
use kiln_mcp::tools::{Config, Server};
use kiln_oracle::{Anim, CamView, Geo, Image, MeshCache, RayOpts};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

const RES: [u32; 2] = [960, 540];

/// Boxes with patches of many greys on a ground of patches.
struct Rays {
    scene: Scene,
    dir: PathBuf,
}

fn grey(p: [f64; 3], cell: f64, seed: u64, far: f64) -> f64 {
    let c = p.map(|x| (x / cell + 1e-4).floor() as i64 as u64);
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ c[0].wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ c[1].wrapping_mul(0x94d0_49bb_1331_11eb) ^ c[2].wrapping_mul(0xd6e8_feb8_6659_fd93);
    x = (x ^ (x >> 31)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 29;
    // far away the patches run into each other
    let k = (1.0 - far / (cell * 150.0)).clamp(0.0, 1.0);
    110.0 + 150.0 * k * ((x % 1000) as f64 / 1000.0 - 0.5)
}

fn turned(m: &Mat4, v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| (0..3).map(|k| m[i][k] * v[k]).sum())
}

fn draw(s: &Scene, dir: &Path, frame: i32, [w, h]: [u32; 2]) -> Image {
    let low = kiln_mcp::geolower::lowered(s, dir).0.into_owned();
    let anim = Anim::load(&low, &mut Assets::new(dir));
    let geo = Geo::build(&low, &anim, &mut MeshCache::new(dir), frame);
    let cam = CamView::active(&low, &anim, &geo.world, frame).unwrap();
    let from = [0, 1, 2].map(|i| cam.m[i][3]);
    let size: Vec<[f64; 3]> = geo.insts.iter().map(|i| low.object(i.id).unwrap().xf.scale.map(f64::from)).collect();
    let pixel = |x: u32, y: u32| {
        let at = [(f64::from(x) + 0.5) / f64::from(w) * 2.0 - 1.0, 1.0 - (f64::from(y) + 0.5) / f64::from(h) * 2.0];
        let way = turned(&cam.m, [at[0] * cam.half[0], at[1] * cam.half[1], -1.0]);
        let n = way.iter().map(|x| x * x).sum::<f64>().sqrt();
        let way = way.map(|x| x / n);
        let Some((i, t)) = geo.ray(from.map(|x| x as f32), way.map(|x| x as f32), 1e4, RayOpts::SEEN) else { return 205 };
        let p = [0, 1, 2].map(|k| from[k] + way[k] * f64::from(t));
        let own = mat4_point(&geo.insts[i].inv, p);
        let ground = geo.insts[i].name == "Ground";
        grey([0, 1, 2].map(|k| own[k] * size[i][k]), if ground { 0.9 } else { 0.17 }, i as u64 + 1, f64::from(t)) as u8
    };
    let rows: Vec<u32> = (0..h).collect();
    let parts: Vec<Vec<u8>> = std::thread::scope(|t| {
        let all: Vec<_> = rows.chunks(h.div_ceil(8) as usize).map(|r| t.spawn(|| r.iter().flat_map(|y| (0..w).map(|x| pixel(x, *y))).collect())).collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    Image { w, h, rgba: parts.concat().into_iter().flat_map(|v| [v, v, v, 255]).collect() }
}

impl RenderBackend for Rays {
    fn backend(&self) -> String {
        "test".into()
    }
    fn engine(&self, _: NativeMode) -> String {
        "test".into()
    }
    fn sync(&mut self, s: &Scene, dir: &Path) -> Result<(), BackendError> {
        (self.scene, self.dir) = (s.clone(), dir.into());
        Ok(())
    }
    fn frame(&mut self, f: i32, r: &FrameReq) -> Result<Image, BackendError> {
        Ok(draw(&self.scene, &self.dir, f, [r.w, r.h]))
    }
    fn video(&mut self, _: &[i32], _: f32, _: &dyn Fn(i32) -> FrameReq, _: &Path, _: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>, _: &mut Between) -> Result<(), BackendError> {
        unreachable!("stills only")
    }
}

/// A yard with sixteen boxes. `cam`: the lines of its camera; `moved`: how far its seventh box, which nothing hides, stands elsewhere.
fn yard(cam: &str, moved: f64) -> String {
    let mut x = 77u32;
    let mut r = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        f64::from(x >> 8) / 16_777_216.0
    };
    let mut t = "kiln 1\nscene yard\ntimeline fps=24 frames=0..23\nrender mode=fast res=960x540 exposure=0\nworld color=0.5,0.5,0.5\nmesh box cube size=1\nmesh flat plane size=80\nmat a base=0.5,0.5,0.5\nobj Ground mesh=flat mat=a\n".to_string();
    for i in 0..16 {
        let (y, high) = (3.0 + f64::from(i) * 0.8, 0.6 + 2.2 * r());
        let (x, a, b) = ((r() - 0.5) * (y * 1.3 + 1.0) + if i == 6 { moved } else { 0.0 }, 0.5 + 0.6 * r(), 0.5 + 0.6 * r());
        t += &format!("obj Box{i} mesh=box mat=a pos={x:.3},{y:.3},{:.4} scale={a:.3},{b:.3},{high:.4}\n", high / 2.0);
    }
    t + "light Sun sun strength=3 rot=50,0,-50\n" + cam + "\n"
}

fn server(name: &str, scene: &str) -> (PathBuf, Server) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("samecam-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("a.kiln"), scene).unwrap();
    let mut c = Config::stub(d.clone(), 0);
    c.render = Box::new(|| Ok(Box::new(Rays { scene: Scene::new("s"), dir: PathBuf::new() }) as _));
    let mut s = Server::new(c);
    let (t, e) = s.call("scene", &json!({"open": "a.kiln"}));
    assert!(!e, "{t}");
    (d, s)
}

fn edit(s: &mut Server, t: &str) -> (String, bool) {
    s.call("edit", &json!({"kiln": t}))
}

fn photo(i: &Image, to: &Path) {
    std::fs::write(to, kiln_mcp::backend::png_bytes(i)).unwrap();
}

/// Where `Cam1` stands in a frame: how far from where it stands in `real`: metres, degrees, share of the lens.
fn off(d: &Path, real: &str, frame: i32) -> [f64; 3] {
    let at = |t: &str| {
        let s = kiln_lang::parse(t).unwrap();
        let anim = Anim::load(&s, &mut Assets::new(d));
        CamView::active(&s, &anim, &anim.pose(&s, frame as f32), frame).unwrap()
    };
    let (a, b) = (at(&std::fs::read_to_string(d.join("a.kiln")).unwrap()), at(real));
    let far = |k: usize| (0..3).map(|i| (a.m[i][k] - b.m[i][k]).powi(2)).sum::<f64>().sqrt();
    [far(3), far(0).max(far(1)).max(far(2)).to_degrees(), (a.half[0] / b.half[0] - 1.0).abs()]
}

const REAL: &str = "cam Cam1 pos=0.3,-2.2,1.7 rot=83,0,-3 lens=32";

#[test]
fn a_camera_goes_to_where_the_photo_was_taken() {
    let (d, mut s) = server("photo", &yard("cam Cam1 pos=0,-2.5,1.5 rot=84.5,0,-1 lens=35", 0.0));
    let real = yard(REAL, 0.45);
    photo(&draw(&kiln_lang::parse(&real).unwrap(), &d, 0, RES), &d.join("real.png"));
    let (t, e) = edit(&mut s, "cam Cam1 like=real.png");
    println!("{t}");
    assert!(!e, "{t}");
    let [go, turn, lens] = off(&d, &real, 0);
    assert!(go < 0.05 && turn < 0.12 && lens < 0.004, "{go} {turn} {lens}");
    // the box that stands elsewhere is the only thing that is told, with the line that brings it there
    let line = t.lines().find(|l| l.starts_with(" Box6: ")).unwrap_or_else(|| panic!("{t}"));
    let by: f64 = line.split("obj Box6 pos+=").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
    assert!((by - 0.45).abs() < 0.06 && t.matches("pos+=").count() == 1, "{t}");
    // it moves the box, and nothing is left to be done
    let fix = line.split("; ").nth(1).unwrap().to_string();
    let (t, e) = edit(&mut s, &format!("{fix}\ncam Cam1 like=real.png"));
    println!("{t}");
    assert!(!e && !t.contains("elsewhere"), "{t}");
    let [go, turn, _] = off(&d, &real, 0);
    assert!(go < 0.03 && turn < 0.08, "{go} {turn}");
    // `undo` takes the camera back
    let (t, e) = edit(&mut s, "undo 2");
    assert!(!e && std::fs::read_to_string(d.join("a.kiln")).unwrap().contains("lens=35"), "{t}");
    // a lens that is known is held
    let (t, e) = edit(&mut s, "cam Cam1 lens=32 like=real.png hold=lens");
    assert!(!e && t.contains("lens held at 32 mm") && std::fs::read_to_string(d.join("a.kiln")).unwrap().contains("lens=32"), "{t}");
    assert!(off(&d, &real, 0)[0] < 0.05);
}

#[test]
fn a_camera_goes_the_way_of_the_film() {
    // the real one goes ahead and turns; ours hangs on a turned place and has a part of that
    let way = "\nclip ref\ntrack ref Cam1.pos linear 0:0.3,-2.2,1.7 23:0.75,-1.6,1.75\ntrack ref Cam1.rot linear 0:83,0,-3 12:83,0,0 23:82,0,1.5";
    let real = yard(&format!("{REAL}{way}"), 0.0);
    let ours = "obj Place pos=1,2,0 rot=0,0,90\ncam Cam1 parent=Place pos=-4.5,1.1,1.6 rot=84,0,-92 lens=34\nclip ref\ntrack ref Cam1.pos linear 0:-4.5,1.1,1.6 23:-3.9,0.7,1.6\nmove Cam1 pan by=2";
    let (d, mut s) = server("film", &yard(ours, 0.0));
    let scene = kiln_lang::parse(&real).unwrap();
    (0..24).for_each(|f| photo(&draw(&scene, &d, f, RES), &d.join(format!("f{f:02}.png"))));
    let made = Command::new("ffmpeg").args(["-v", "error", "-nostdin", "-y", "-framerate", "24", "-i", "f%02d.png", "-c:v", "mjpeg", "-q:v", "2", "real.mov"]).current_dir(&d).status().expect("ffmpeg");
    assert!(made.success());
    let (t, e) = edit(&mut s, "cam Cam1 like=real.mov");
    println!("{t}");
    assert!(!e, "{t}");
    for f in [0, 6, 12, 18, 23] {
        let [go, turn, lens] = off(&d, &real, f);
        assert!(go < 0.08 && turn < 0.2 && lens < 0.006, "frame {f}: {go} {turn} {lens}");
    }
    // where it stands its own numbers say, in the clip that had them
    let text = std::fs::read_to_string(d.join("a.kiln")).unwrap();
    assert!(text.contains("track ref Cam1.pos linear") && text.contains("track ref Cam1.rot linear") && text.contains("parent=Place") && !text.contains("move Cam1"), "{text}");
    // by its number it is the same shot, and there nothing is left to do
    let (t, e) = edit(&mut s, "cam Cam1 like=real.mov shot=1");
    println!("{t}");
    assert!(!e && t.contains("Cam1 stands right already"), "{t}");
    // a part of it alone: the way before and after it stays
    let (t, e) = edit(&mut s, "track ref Cam1.rot linear 0:83,0,-93 12:83,0,-90 14:85,0,-85 16:85,0,-85 18:82.45,0,-89.18 23:82,0,-88.5");
    assert!(!e && off(&d, &real, 15)[1] > 2.0, "{t}");
    let (t, e) = edit(&mut s, "cam Cam1 like=real.mov at=0.45..0.85");
    println!("{t}");
    assert!(!e, "{t}");
    for f in [0, 6, 11, 13, 15, 17, 20, 23] {
        let [go, turn, _] = off(&d, &real, f);
        assert!(go < 0.08 && turn < 0.2, "frame {f}: {go} {turn}");
    }
    // a moment of a film has no way
    let (t, e) = edit(&mut s, "cam Cam1 like=real.mov at=0.5");
    assert!(e && t.contains("Cam1 moves, and that is one moment"), "{t}");
}

#[test]
fn a_zoom_becomes_keys_of_the_lens() {
    let real = yard(&format!("{REAL}\nclip ref\ntrack ref Cam1.lens linear 0:32 6:32 18:44 23:44"), 0.0);
    let (d, mut s) = server("zoom", &yard("cam Cam1 pos=0.1,-2.4,1.6 rot=84,0,-2 lens=34", 0.0));
    let scene = kiln_lang::parse(&real).unwrap();
    (0..24).for_each(|f| photo(&draw(&scene, &d, f, RES), &d.join(format!("f{f:02}.png"))));
    let made = Command::new("ffmpeg").args(["-v", "error", "-nostdin", "-y", "-framerate", "24", "-i", "f%02d.png", "-c:v", "mjpeg", "-q:v", "2", "real.mov"]).current_dir(&d).status().expect("ffmpeg");
    assert!(made.success());
    let (t, e) = edit(&mut s, "cam Cam1 like=real.mov");
    println!("{t}");
    assert!(!e && t.contains("it zooms from 32 to 4"), "{t}");
    for f in [0, 6, 9, 12, 15, 18, 23] {
        let [go, turn, lens] = off(&d, &real, f);
        assert!(go < 0.08 && turn < 0.2 && lens < 0.015, "frame {f}: {go} {turn} {lens}");
    }
    // it stands still while it does
    let text = std::fs::read_to_string(d.join("a.kiln")).unwrap();
    assert!(text.contains("track keys Cam1.lens linear 0:") && !text.contains("Cam1.pos linear"), "{text}");
}

#[test]
fn what_cannot_be_done_is_said() {
    let (d, mut s) = server("said", &yard("obj Look pos=0.18,8,0.49\ncam Cam1 pos=0,-2.5,1.5 rot=84.5,0,-1 lens=35\ncon Cam1 track_to target=Look track=-z up=y", 0.0));
    let scene = kiln_lang::parse(&yard(REAL, 0.0)).unwrap();
    photo(&draw(&scene, &d, 0, RES), &d.join("real.png"));
    let mut bad = |t: &str| {
        let (t, e) = edit(&mut s, t);
        assert!(e, "{t}");
        t
    };
    assert!(bad("cam Cam2 like=real.png").contains("there is no camera Cam2"));
    assert!(bad("cam Box1 like=real.png").contains("Box1"));
    assert!(bad("cam Cam1 like=none.png").contains("none.png"));
    // a camera that something else leads gets another one beside it, in a line that works
    let t = bad("cam Cam1 like=real.png");
    assert!(t.contains("leads Cam1, not its own numbers"), "{t}");
    let line = t.split("its shot: ").nth(1).unwrap().lines().next().unwrap().to_string();
    assert!(line.starts_with("cam Cam1_real pos=0,-2.5,1.5 rot="), "{line}");
    let (t, e) = edit(&mut s, &line);
    assert!(!e, "{t}");
    let k = kiln_lang::parse(&std::fs::read_to_string(d.join("a.kiln")).unwrap()).unwrap();
    let id = k.index().find(Kind::Object, "Cam1_real").unwrap();
    let ObjKind::Camera(c) = &k.object(id).unwrap().kind else { panic!() };
    assert!((c.lens - 32.0).abs() < 0.2, "{}", c.lens);
}

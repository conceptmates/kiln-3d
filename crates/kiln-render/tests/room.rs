//! The light of a closed room in `fast` (`world room_light=`). Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it
//! alone on the graphics card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 96;

fn light(f: &Frame) -> [f64; 3] {
    // from sRGB to light, over the whole picture
    let to = |v: u8| if v < 11 { f64::from(v) / 255.0 / 12.92 } else { ((f64::from(v) / 255.0 + 0.055) / 1.055).powf(2.4) };
    [0, 1, 2].map(|c| f.rgba.iter().skip(c).step_by(4).map(|v| to(*v)).sum::<f64>() / f64::from(N * N))
}

/// A room without windows under a bright blue sky, lit by one lamp: `fast` is as bright as `pt` and has none of the blue. In the
/// same room without its walls nothing changes, and `pt` draws the same picture before and after.
#[test]
fn a_closed_room_does_not_see_the_sky() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let text = |world: &str, closed: bool| {
        let wall = |n: usize, p: &str, s: &str| format!("obj w{n} mesh=b mat=w pos={p} scale={s}\n");
        let mut t = format!(
            "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=0.2,0.5,1 strength=1.5 reflect=0 {world}\nmat w base=0.6,0.55,0.5 rough=0.9\n\
             mesh b cube size=1\nlight L point pos=0,0,2.2 power=60 radius=0.1\ncam C pos=0,-1.7,1.4 rot=85,0,0 lens=24\n"
        );
        t += &wall(0, "0,0,-0.05", "4,4,0.1");
        t += &wall(1, "0.6,0.8,0.4", "0.8,0.8,0.8");
        if closed {
            for (i, (p, s)) in [("0,0,2.65", "4,4,0.1"), ("0,2,1.3", "4,0.1,2.8"), ("0,-2,1.3", "4,0.1,2.8"), ("2,0,1.3", "0.1,4,2.8"), ("-2,0,1.3", "0.1,4,2.8")].iter().enumerate() {
                t += &wall(i + 2, p, s);
            }
        }
        t
    };
    let scene = |world: &str, closed: bool| kiln_lang::parse(&text(world, closed)).unwrap();
    let (fast, pt) = (RenderRequest::fast_final(N, N, 32), RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) });
    let mut a = Assets::new(".");

    s.load(&scene("", true), &mut a).unwrap();
    let truth = s.render(&pt).unwrap();
    let with = s.render(&fast).unwrap();
    let room = s.last_room().expect("a closed room");
    assert!(room.open < 0.01 && room.taken == 1, "{room:?}");
    assert_eq!(s.render(&pt).unwrap().rgba, truth.rgba, "pt sees the light that is for fast");
    assert!(s.last_room().is_none());
    s.render(&fast).unwrap();
    assert_eq!(s.last_room().map(|r| r.taken), Some(0), "the same place needs no second picture");
    s.load(&scene("room_light=false", true), &mut a).unwrap();
    let without = s.render(&fast).unwrap();
    assert!(s.last_room().is_none());
    let (t, w, o) = (light(&truth), light(&with), light(&without));
    eprintln!("pt {t:.3?}, fast {w:.3?}, without the room's light {o:.3?}");
    let off = |x: &[f64; 3]| (0..3).map(|c| (x[c] / t[c] - 1.0).abs()).fold(0.0, f64::max);
    assert!(off(&w) < 0.2, "{:.2} off pt", off(&w));
    assert!(off(&o) > 0.5, "{:.2} off pt without it", off(&o));

    // `fast` against `pt`, each light counted once
    let cam = "cam C pos=0,-1.7,1.4 rot=85,0,0 lens=24\n";
    let lamp = "light L point pos=0,0,2.2 power=60 radius=0.1\n";
    let world = "world color=0.2,0.5,1 strength=1.5 reflect=0 \n";
    let front = "obj w4 mesh=b mat=w pos=0,-2,1.3 scale=4,0.1,2.8\n";
    let right = "obj w5 mesh=b mat=w pos=2,0,1.3 scale=0.1,4,2.8\n";
    let room = text("", true);
    let but = |changes: &[(&str, &str)], more: &str| {
        let mut t = room.clone();
        for (a, b) in changes {
            assert_eq!(t.matches(a).count(), 1, "{a}");
            t = t.replace(a, b);
        }
        t + more
    };
    // a sky with a sun 20 degrees up in the direction of the open side
    let mut sky = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 64 +X 128\n".to_vec();
    for i in 0..128 * 64 {
        let sun = i / 128 == 24 && i % 128 < 2;
        sky.extend(if sun { [250, 230, 200, 138] } else { [60, 90, 150, 128] });
    }
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("room");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("sun.hdr"), sky).unwrap();
    let mut a = Assets::new(&dir);

    let mirror = "mat mirror base=1,1,1 metal=1 rough=0.02\nobj m mesh=b mat=mirror pos=-1.5,1.5,1.3 rot=0,0,20 scale=1.6,0.1,2\n";
    let close = (cam, "cam C pos=0.5,-0.5,1.4 rot=90,0,45 lens=80\n");
    let pane = "mat pane base=1,1,1 rough=0 transmission=1 ior=1.45\nobj p mesh=b mat=pane pos=-0.5,0.5,1.4 rot=0,0,45 scale=1,0.05,1\n";
    let window = "mat clear base=1,1,1 rough=0 transmission=1 ior=1.5 shadow=clear\nobj p mesh=b mat=clear pos=2,0,1.3 scale=0.02,4,2.8\n";
    let outside = window.to_string() + "light a area pos=2.3,0,1.3 rot=0,90,0 size=1.5,1.5 power=150\n";
    let glow = "mat glow base=0,0,0 emit=1,0.7,0.4 emit_strength=12\nobj g mesh=b mat=glow pos=-1,0.5,2.5 scale=1,1,0.05\n";
    let cases = [
        ("a mirror shows the wall behind the camera", but(&[close], mirror)),
        ("so it does behind glass", but(&[close], &(mirror.to_string() + pane))),
        ("and the sky where that wall is missing", but(&[close, (front, "")], mirror)),
        ("a room with a mirror in it", but(&[], mirror)),
        ("a lamp close behind a clear pane", but(&[(lamp, ""), (right, "")], &outside)),
        ("the sun of a sky photo from the open side", but(&[(lamp, ""), (right, ""), (world, "world hdri=\"sun.hdr\" reflect=0\n")], "")),
        ("a roof of clear glass", but(&[("obj w2 mesh=b mat=w pos=0,0,2.65 scale=4,4,0.1\n", "obj w2 mesh=b mat=clear pos=0,0,2.65 scale=4,4,0.02\nmat clear base=1,1,1 rough=0 transmission=1 ior=1.5 shadow=clear\n")], "")),
        ("the same sun through a clear pane", but(&[(lamp, ""), (right, ""), (world, "world hdri=\"sun.hdr\" reflect=0\n")], window)),
        ("lit by a glowing surface alone", but(&[(lamp, "")], glow)),
        ("a wall that only the camera does not see", but(&[(cam, "cam C pos=0,-6,1.4 rot=88,0,0 lens=40\n"), (front, &front.replace('\n', " camera=false\n"))], "")),
    ];
    let mut wrong = vec![];
    for (what, t) in &cases {
        s.load(&kiln_lang::parse(t).unwrap(), &mut a).unwrap();
        let [t, w] = [&pt, &fast].map(|r| light(&s.render(r).unwrap()));
        eprintln!("{what}: pt {t:.3?}, fast {w:.3?}, room {:?}", s.last_room().map(|r| r.open));
        // glass looks up a mirror behind it by direction alone, not by place: another bit of the wall
        let most = if what.contains("behind glass") { 0.35 } else { 0.25 };
        if (0..3).any(|c| (w[c] / t[c] - 1.0).abs() > most) {
            wrong.push(what);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");

    // the picture of a place around it is sky too
    let dome = text("", false) + "mat far base=0.3,0.5,0.9 unlit=true\nobj d mesh=b mat=far scale=60\n";
    s.load(&kiln_lang::parse(&dome).unwrap(), &mut a).unwrap();
    s.render(&fast).unwrap();
    assert!(s.last_room().is_none(), "a dome is no room: {:?}", s.last_room());

    let open = [scene("", false), scene("room_light=false", false)].map(|k| {
        s.load(&k, &mut a).unwrap();
        let f = s.render(&fast).unwrap();
        assert!(s.last_room().is_none(), "a floor under the sky is no room: {:?}", s.last_room());
        f.rgba
    });
    assert_eq!(open[0], open[1]);
}

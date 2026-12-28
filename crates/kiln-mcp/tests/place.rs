//! `world pano=`: what the answer says of a 360 picture, and the rule for the camera.
use kiln_mcp::{place, Config, Server};
use serde_json::json;

/// A sky with a small sun 40 degrees high over +y (left of the middle), over grey ground.
fn photo(dir: &std::path::Path, w: u32, h: u32) {
    let at = [0.0f32, 40f32.to_radians().cos(), 40f32.to_radians().sin()];
    let i = image::RgbImage::from_fn(w, h, |x, y| {
        let (phi, up) = (std::f32::consts::PI * (1.0 - 2.0 * (x as f32 + 0.5) / w as f32), std::f32::consts::PI * (0.5 - (y as f32 + 0.5) / h as f32));
        let d = [up.cos() * phi.cos(), up.cos() * phi.sin(), up.sin()];
        let off = d.iter().zip(at).map(|(a, b)| a * b).sum::<f32>().clamp(-1.0, 1.0).acos().to_degrees();
        image::Rgb(match (off < 2.0, up > 0.0) {
            (true, _) => [255; 3],
            (_, true) => [90 + (90.0 * (-off / 15.0).exp()) as u8, 130, 200],
            _ => [92, 90, 84],
        })
    });
    i.save(dir.join("place.png")).unwrap();
}

#[test]
fn says_what_it_measured_and_how_the_camera_may_move() {
    let d = std::env::temp_dir().join(format!("kiln-place-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    photo(&d, 512, 256);
    let mut sv = Server::new(Config::stub(d.clone(), 0));
    sv.call("scene", &json!({"open": "s.kiln"}));
    let mut edit = |t: &str| sv.call("edit", &json!({"kiln": t})).0;
    let t = edit("world pano=place.png ground=1.6");
    for want in ["512x256, closed all round", "an estimate", "sun 40", "light Sun sun", "dome 30 m", "too coarse", "not measured", "Key is gone"] {
        assert!(t.contains(want), "{want}: {t}");
    }
    // a second edit does not say it again
    assert!(!edit("world strength=1.1").contains("closed all round"));
    let t = edit("timeline fps=24 frames=0..10\nclip c\ntrack c Cam.pos linear 0:0,-4,1.2 10:2,-4,1.2");
    assert!(t.contains("! pano: the camera travels") && t.contains("dome="), "{t}");
    let t = edit("rm track c Cam.pos\ntrack c Cam.pos linear 0:0,-4,1.2 10:0.1,-4,1.2");
    assert!(t.contains("\npano: the camera travels") && t.contains("px over the shot") && t.contains("about 1 m of travel"), "{t}");
    let t = edit("world sky=true");
    assert!(t.contains("both make the sky") && t.contains("pano=none"), "{t}");
    let t = edit("world time=golden");
    assert!(t.contains("took pano assets/web/"), "{t}");
    photo(&d, 512, 200);
    let s = kiln_lang::parse("scene s\nworld pano=place.png\ncam C\n").unwrap();
    assert!(place::told(&s, &d).unwrap().contains("not a full 360 picture"));
    let s = kiln_lang::parse("scene s\nworld pano=none.png\ncam C\n").unwrap();
    assert!(place::told(&s, &d).unwrap().starts_with("! world pano=none.png"));
    // a film: its pictures one after the other, and what is wrong with it
    photo(&d, 512, 256);
    for f in 0..3 {
        std::fs::copy(d.join("place.png"), d.join(format!("go_{f:03}.png"))).unwrap();
    }
    let s = kiln_lang::parse("scene s\ntimeline fps=24 frames=0..9\nworld pano=\"go_###.png\" ground=1.6\ncam C\n").unwrap();
    let t = place::told(&s, &d).unwrap();
    assert!(t.contains("a film: 3 pictures") && t.contains("stands still from f2") && !t.contains("light changes"), "{t}");
    std::fs::remove_dir_all(d).ok();
}

/// Sky over sand, the line between them at `y` (0 top, 1 bottom).
fn shore(dir: &std::path::Path, name: &str, y: f32) {
    let i = image::RgbImage::from_fn(640, 480, |_, r| image::Rgb(if (r as f32) < y * 480.0 { [150, 180, 215] } else { [150, 130, 100] }));
    i.save(dir.join(name)).unwrap();
}

#[test]
fn an_ordinary_photo_brings_its_camera() {
    let d = std::env::temp_dir().join(format!("kiln-photo-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    shore(&d, "a.png", 0.4);
    shore(&d, "b.png", 0.6);
    let mut sv = Server::new(Config::stub(d.clone(), 0));
    sv.call("scene", &json!({"open": "s.kiln"}));
    let mut edit = |t: &str| sv.call("edit", &json!({"kiln": t})).0;
    // the camera of a new scene goes to where the photo was taken: eye level is over the middle, so it looks down
    let t = edit("world photo=a.png by=\"A B\" licence=CC0");
    for want in ["photo 640x480 taken in", "Cam, which nobody had moved", "pos=0,-5,1.6 rot=84.", "render res=1280x960 all of it", "28 mm is a guess", "eye level at 0.4, where the sky ends in a straight line", "fall to the right rot=45,0,-90"] {
        assert!(t.contains(want), "{want}: {t}");
    }
    // it follows while nobody touches it: another photo, a better horizon, another shape of the film
    let t = edit("world photo=b.png");
    assert!(t.contains("rot=95.") && !t.contains("falls") && t.contains("licence unknown"), "{t}");
    let t = edit("world horizon=0.5 lens=36");
    assert!(t.contains("rot=90,0,0") && t.contains("eye level at 0.5\n") && t.contains("lens 36 mm;"), "{t}");
    let t = edit("render res=720x1280");
    assert!(t.contains("cam Cam lens=48 ") && t.contains("the film shows 42% of the photo"), "{t}");
    edit("render res=1280x960");
    // another photo has another lens and horizon
    let t = edit("world photo=a.png");
    assert!(t.contains("28 mm is a guess") && t.contains("eye level at 0.4,"), "{t}");
    // a camera of one's own stays, and is told when it looks past the photo
    let t = edit("cam Cam lens=50 pos=0,-3,1.6 rot=88,0,90");
    assert!(t.contains("! photo: at f0 100% of the view is beside the photo") || t.contains("! photo: at f1 100% of the view is beside the photo"), "{t}");
    let t = edit("world photo=b.png");
    assert!(t.contains("your camera stays as it is") && t.contains("`cam Cam lens=28 pos=0,-3,1.6 rot=95."), "{t}");
    // without one it is written
    let t = edit("rm cam Cam\nworld horizon=0.55");
    assert!(t.contains("the scene had no camera, now it has the photo's: cam Cam "), "{t}");
    let t = edit("world pano=b.png");
    assert!(t.contains("photo= and pano= both make the place"), "{t}");
    let t = edit("world photo=none.png");
    assert!(t.contains("none.png"), "{t}");
    std::fs::remove_dir_all(d).ok();
}

/// `.npy` with the distance of each pixel.
fn npy(path: &std::path::Path, w: usize, h: usize, z: impl Fn(usize, usize) -> f32) {
    let head = format!("{{'descr': '<f4', 'fortran_order': False, 'shape': ({h}, {w}), }}");
    let mut b = b"\x93NUMPY\x01\x00".to_vec();
    b.extend((head.len() as u16).to_le_bytes());
    b.extend(head.bytes());
    b.extend((0..w * h).flat_map(|i| z(i % w, i / w).to_le_bytes()));
    std::fs::write(path, b).unwrap();
}

#[test]
fn a_depth_file_lets_things_go_behind() {
    let d = std::env::temp_dir().join(format!("kiln-behind-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    shore(&d, "a.png", 0.4);
    // eye level at 0.4 as in the photo, 3 units over the ground; a wall 12 units away in the middle
    let f = 28.0 / 36.0 * 640.0;
    let pitch = (-0.1 * 480.0 / f as f32).atan();
    npy(&d.join("a.npy"), 320, 240, |x, y| {
        let up = (119.5 - y as f32) / 120.0 * 240.0 / f as f32;
        let down = -(up * pitch.cos() + pitch.sin());
        let ground = if down > 0.005 { 3.0 / down } else { f32::NAN };
        if (130..190).contains(&x) && y > 60 { ground.min(12.0) } else { ground }
    });
    npy(&d.join("b.npy"), 300, 300, |_, _| 1.0);
    let mut sv = Server::new(Config::stub(d.clone(), 0));
    sv.call("scene", &json!({"open": "s.kiln"}));
    let mut edit = |t: &str| sv.call("edit", &json!({"kiln": t})).0;
    let t = edit("world photo=a.png");
    assert!(t.contains("that takes depth="), "{t}");
    // the metres of black and white, of a picture that was not given
    let t = edit("world depth_ends=1,2");
    assert!(t.contains("depth_ends"), "{t}");
    let t = edit("world photo=a.png depth=a.npy");
    // 12 units of 3 over the ground are 6.4 m of 1.6
    assert!(t.contains("gives the metres") && t.contains("6.4 to 6.4 m away: things go behind it") && !t.contains("has eye level"), "{t}");
    let t = edit("world photo=a.png depth=b.npy");
    assert!(t.contains("another shape"), "{t}");
    std::fs::remove_dir_all(d).ok();
}

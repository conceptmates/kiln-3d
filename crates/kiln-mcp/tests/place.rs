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

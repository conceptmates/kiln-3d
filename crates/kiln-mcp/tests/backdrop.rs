//! `add photo=`: a photo of what is far away behind the scene.
use kiln_mcp::{Config, Server};
use kiln_oracle::{geo::MeshCache, Anim, CamView, Geo};
use serde_json::json;
use std::path::Path;

/// A rough hill under a smooth sky as a camera with a 50 mm lens writes it.
fn hill() -> Vec<u8> {
    let i = image::RgbImage::from_fn(1200, 800, |x, y| {
        let ridge = 400.0 - 150.0 * (x as f32 / 190.0).sin();
        let grain = ((x / 2).wrapping_mul(7919) ^ (y / 2).wrapping_mul(104_729)).wrapping_mul(2_654_435_761) >> 24;
        let k = 0.6 + 0.8 * grain as f32 / 255.0;
        image::Rgb(if y as f32 >= ridge { [90.0 * k, 75.0 * k, 50.0 * k].map(|v| v as u8) } else { [90, 140, 210].map(|v| v + (y / 25) as u8) })
    });
    let mut b = vec![];
    i.write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Jpeg).unwrap();
    // FocalLengthIn35mmFilm (short) in the Exif part of a big-endian TIFF
    let mut t = b"Exif\0\0MM\0\x2a\0\0\0\x08".to_vec();
    t.extend([0, 1, 0x87, 0x69, 0, 4, 0, 0, 0, 1, 0, 0, 0, 26, 0, 0, 0, 0]);
    t.extend([0, 1, 0xa4, 0x05, 0, 3, 0, 0, 0, 1, 0, 50, 0, 0, 0, 0, 0, 0]);
    let n = (t.len() + 2) as u16;
    let mut o = b[..2].to_vec();
    o.extend([0xff, 0xe1]);
    o.extend(n.to_be_bytes());
    o.extend(t);
    o.extend(&b[2..]);
    o
}

fn ask(s: &mut Server, kiln: &str) -> (String, bool) {
    s.call("edit", &json!({"kiln": kiln}))
}

/// Where the point `x`, `y` of the sheet (-0.5 to 0.5) is seen in the first frame, and its height.
fn seen(d: &Path, x: f32, y: f32) -> ((f64, f64, f64), f64) {
    let s = kiln_lang::parse(&std::fs::read_to_string(d.join("a.kiln")).unwrap()).unwrap();
    let a = Anim::default();
    let g = Geo::build(&s, &a, &mut MeshCache::new(d), s.timeline.start);
    let m = g.world[&s.objects.iter().find(|o| o.name == "Coast").unwrap().id];
    let p: [f64; 3] = std::array::from_fn(|i| m[i][0] * f64::from(x) + m[i][1] * f64::from(y) + m[i][3]);
    let c = CamView::active(&s, &a, &g.world, s.timeline.start).unwrap();
    (c.project(p.map(|v| v as f32)).unwrap(), p[2])
}

#[test]
fn a_photo_stands_behind_the_scene_as_its_lens_saw_it() {
    let d = std::env::temp_dir().join(format!("kiln-backdrop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("hill.jpg"), hill()).unwrap();
    let mut s = Server::new(Config::stub(d.clone(), 0));
    s.call("scene", &json!({"open": "a.kiln"}));
    let (t, bad) = ask(
        &mut s,
        "timeline fps=24 frames=1..48\nrender res=960x540\nworld sky=true\nlight Sun sun strength=3 rot=50,0,60\n\
         mesh g plane size=9000\nmat Sea base=0.1,0.2,0.3 rough=0.1\nobj Sea mesh=g mat=Sea\n\
         cam Cam lens=50 pos=3,-10,2 rot=88,0,-20\nclip c\ntrack c Cam.pos linear 1:3,-10,2 48:5,-10,2",
    );
    assert!(!bad, "{t}");
    let (t, bad) = ask(&mut s, "add photo=hill.jpg name=Coast far=4000 horizon=0.625 sky=cut by=\"Ann Lee\" licence=CC0");
    println!("{t}");
    assert!(!bad, "{t}");
    for w in ["Coast: photo 1200x800, lens 50 mm from the file", "its sky is cut", "4000 m away, slides 0.7 px over f1..f48", "comes from the right"] {
        assert!(t.contains(w), "{w}: {t}");
    }
    assert!(!t.contains("nothing below") && !t.contains("Coast frame") && !t.contains("Cam: Coast") && !t.contains("times larger"), "{t}");
    assert!(!t.contains("edge is in the picture") && !t.contains("eye level taken") && !t.contains("side is in"), "{t}");
    // eye level of the photo is that of the camera, in the middle of its way, and the lens is the same: life size
    let text = std::fs::read_to_string(d.join("a.kiln")).unwrap();
    let line = text.lines().find(|l| l.starts_with("obj Coast")).unwrap();
    assert!(line.contains("shadow=false"), "{line}");
    let scale: Vec<f32> = line.split("scale=").nth(1).unwrap().split([' ', ',']).take(2).map(|v| v.parse().unwrap()).collect();
    // the row 0.625 of the photo, on the sheet that begins lower
    let whole = scale[0] * 800.0 / 1200.0;
    let y = 0.375 * whole / scale[1] - 0.5;
    let ((x, _, z), up) = seen(&d, 0.0, y);
    assert!((up - 2.0).abs() < 1.0, "{up}");
    assert!((z - 4000.0).abs() < 20.0 && (x - 0.5).abs() < 0.003, "{x} {z}");
    let wide = seen(&d, 0.5, y).0.0 - seen(&d, -0.5, y).0.0;
    assert!((wide - 1.0).abs() < 0.05, "{wide}");
    // who took it
    assert!(std::fs::read_to_string(d.join("PROJECT.kiln.md")).unwrap().contains("photo by Ann Lee, CC0"));
    assert_eq!(std::fs::read_dir(d.join("assets/web")).unwrap().count(), 1);

    // again: the same one, moved; what is not known is named
    let (t, bad) = ask(&mut s, "add photo=hill.jpg name=Coast far=900 mirror=true");
    assert!(!bad && t.contains("with its own sky") && t.contains("`world sky=false color=0.") && !t.contains("upper edge") && t.contains("eye level taken at its middle"), "{t}");
    assert_eq!(std::fs::read_to_string(d.join("a.kiln")).unwrap().matches("obj Coast").count(), 1);
    // a photo that is too narrow is enlarged, and one with its own size shows its sides
    let (t, _) = ask(&mut s, "cam Cam lens=20\nadd photo=hill.jpg name=Coast horizon=0.625");
    assert!(t.contains("times larger to fill the view (lens=50 is life size)") && !t.contains("side is in"), "{t}");
    let (t, _) = ask(&mut s, "add photo=hill.jpg name=Coast horizon=0.625 lens=50");
    assert!(t.contains("its side is in the picture"), "{t}");
    // without water before it
    let (t, _) = ask(&mut s, "rm obj Sea\ncam Cam lens=24\nadd photo=hill.jpg name=Coast horizon=0.625");
    assert!(t.contains("its lower edge is in the picture"), "{t}");
    // never in the place of something else
    let (t, bad) = ask(&mut s, "mesh b cube size=1\nobj Box mesh=b\nadd photo=hill.jpg name=Box");
    assert!(bad && t.contains("another name="), "{t}");
    let (t, bad) = ask(&mut s, "add photo=hill.jpg size=4");
    assert!(bad && t.contains("add photo=<link or file>"), "{t}");
    std::fs::remove_dir_all(&d).unwrap();
}

//! Pictures from links and files (`kiln_mcp::web`) against a server on this computer: never the live net.
use kiln_mcp::assets::{Lib, Net};
use kiln_mcp::web;
use kiln_mcp::{Config, Server};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};

/// A picture of rough ground, `w` x `h`; `kind`: jpg or png.
fn picture(w: u32, h: u32, kind: image::ImageFormat) -> Vec<u8> {
    let i = image::RgbImage::from_fn(w, h, |x, y| {
        let k = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519)).wrapping_mul(3_266_489_917) >> 25;
        image::Rgb([90 + k as u8 / 2, 70 + k as u8 / 2, 50 + k as u8 / 2])
    });
    let mut b = vec![];
    i.write_to(&mut std::io::Cursor::new(&mut b), kind).unwrap();
    b
}

/// A small web: `open.org` is a public place, `home.org` leads into a private network, though both end at this server.
fn net() -> Net {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    std::thread::spawn(move || {
        let photo = picture(1200, 1200, image::ImageFormat::Jpeg);
        let mut drops = 0;
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let mut b = [0u8; 4096];
            let n = c.read(&mut b).unwrap_or(0);
            let req = String::from_utf8_lossy(&b[..n]).to_string();
            let path = req.split(' ').nth(1).unwrap_or("").to_string();
            let low = req.to_lowercase();
            // nothing about the user, no other name
            assert!(low.contains("user-agent: kiln\r\n") && !low.contains("cookie") && !low.contains("referer"), "{req}");
            let to = |u: &str| format!("HTTP/1.1 302 Found\r\nLocation: {u}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes();
            let ok = |kind: &str, b: &[u8]| {
                let mut o = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).into_bytes();
                o.extend(b);
                o
            };
            let answer = match path.as_str() {
                "/oak.jpg?key=secret" | "/oak.jpg" => ok("image/jpeg", &photo),
                // a line that drops connections: twice, or for good
                "/drops" if drops < 2 => {
                    drops += 1;
                    continue;
                }
                "/dead" => continue,
                "/drops" => ok("image/jpeg", &photo),
                "/moved" => to("https://open.org/oak.jpg"),
                "/inside" => to("https://home.org/oak.jpg"),
                "/plain" => to("http://open.org:81/oak.jpg"),
                "/number" => to("https://127.0.0.1/oak.jpg"),
                "/round" => to("https://open.org/round"),
                "/page" => ok("text/html", b"<!doctype html><title>Oak</title>"),
                // says it is a picture
                "/lie.jpg" => ok("image/jpeg", b"#!/bin/sh\necho no"),
                "/endless" => {
                    let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nConnection: close\r\n\r\n");
                    let part = vec![0xffu8; 1 << 20];
                    while c.write_all(&part).is_ok() {}
                    continue;
                }
                _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
            };
            let _ = c.write_all(&answer);
        }
    });
    let names = [("open.org", "93.184.215.14"), ("home.org", concat!("192", ".168.1.20")), ("meta.org", "169.254.169.254")];
    Net::Local { at, names: names.map(|(n, a)| (n.to_string(), a.parse().unwrap())).to_vec() }
}

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiln-web-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn links_are_followed_only_on_the_open_web() {
    let n = net();
    let get = |u: &str| web::fetch(u, &n).map(|b| b.len()).map_err(|e| format!("{} | {}", e.msg, e.hint));
    let size = get("https://open.org/oak.jpg").unwrap();
    assert!(size > 10_000);
    assert_eq!(get("https://open.org/moved"), Ok(size));
    assert_eq!(get("https://open.org/drops"), Ok(size), "the third try brings it");
    for (u, why) in [
        ("https://home.org/oak.jpg", "private network"),
        ("https://meta.org/latest/meta-data", "private network"),
        ("https://open.org/inside", "private network"),
        ("https://open.org/number", "not a name on the web"),
        ("https://open.org/round", "too many redirects"),
        ("https://open.org/gone", "answers 404"),
        ("https://nowhere.org/a.jpg", "no connection to nowhere.org, tried 3 times; the scene is unchanged"),
        ("https://open.org/dead", "no connection to open.org, tried 3 times; the scene is unchanged"),
        ("https://open.org/page", "is a page, not a picture"),
        ("https://open.org/page", "direct link"),
        ("https://open.org/endless", "more than 32 MB"),
        ("http://open.org/oak.jpg", "only https"),
        ("https://localhost/oak.jpg", "not a name on the web"),
    ] {
        let e = get(u).unwrap_err();
        assert!(e.contains(why), "{u}: {e}");
    }
    assert!(get("https://open.org/plain").is_err());
    let off = web::fetch("https://open.org/oak.jpg", &Net::Off).unwrap_err();
    assert!(off.msg.contains("downloads are off"), "{off:?}");
}

#[test]
fn what_is_kept_has_a_number_for_a_name() {
    let (n, d) = (net(), folder("kept"));
    let c = web::Credit { by: "A\nB".into(), licence: "CC BY 4.0".into(), page: String::new() };
    assert!(web::take("https://open.org/lie.jpg", &c, &n, &d, None, false).is_err());
    assert!(!d.join("assets").exists(), "nothing of it stays");
    let t = web::take("https://open.org/oak.jpg?key=secret", &c, &n, &d, None, false).unwrap();
    assert!(t.file.starts_with("assets/web/") && t.file.ends_with("/photo.jpg") && !t.file.contains("oak"), "{}", t.file);
    assert!(t.new_bytes > 0 && (t.is.w, t.is.h) == (1200, 1200));
    let note = std::fs::read_to_string(d.join(&t.file).with_file_name("CREDIT.txt")).unwrap();
    assert_eq!(note, "photo by A B, CC BY 4.0, https://open.org/oak.jpg\n");
    // the second time it is here, also without a net
    assert_eq!(web::take("https://open.org/oak.jpg?key=secret", &Default::default(), &Net::Off, &d, None, false).unwrap().new_bytes, 0);
    assert_eq!(std::fs::read_to_string(d.join(&t.file).with_file_name("CREDIT.txt")).unwrap(), note, "the credit stays");
    // a file of the user stays where it is; its folder is nobody's business
    let far = folder("far");
    std::fs::write(far.join("Oak old.png"), picture(300, 200, image::ImageFormat::Png)).unwrap();
    let from = far.join("Oak old.png");
    let t = web::take(from.to_str().unwrap(), &Default::default(), &n, &d, None, false).unwrap();
    let note = std::fs::read_to_string(d.join(&t.file).with_file_name("CREDIT.txt")).unwrap();
    assert_eq!(note, "photo by unknown, licence unknown, Oak old.png\n");
    assert!(from.is_file());
    for p in [d, far] {
        std::fs::remove_dir_all(p).unwrap();
    }
}

fn server(dir: &Path, net: Net) -> Server {
    let lib = Lib { cache: dir.join("cache"), net };
    let mut s = Server::new(Config { assets: lib, ..Config::stub(dir.to_path_buf(), 0) });
    ask(&mut s, "scene", json!({"open": "a.kiln"}));
    s
}

fn ask(s: &mut Server, tool: &str, a: Value) -> String {
    let (t, bad) = s.call(tool, &a);
    assert!(!bad, "{a}: {t}");
    t
}

#[test]
fn one_line_from_link_to_surface() {
    let d = folder("line");
    let mut s = server(&d, net());
    let mut edit = |k: &str| ask(&mut s, "edit", json!({"kiln": k}));
    let t = edit("mesh p plane size=3\nobj Table mesh=p mat=Oak\nmat Oak tex=https://open.org/oak.jpg");
    println!("{t}");
    assert!(t.contains("Oak: photo 1200x1200 (0.4 MB fetched), ") && t.contains("sharp") && t.contains("even light"), "{t}");
    assert!(t.contains("1.2 m across is a guess (oak)") && t.contains("tex_repeat=2.5 (Table 3 m)"), "{t}");
    assert!(t.contains("licence unknown: fine for tests, check before you publish"), "{t}");
    let file = |d: &Path| std::fs::read_to_string(d.join("a.kiln")).unwrap();
    assert!(file(&d).contains("base_tex=\"assets/web/") && !file(&d).contains("open.org"), "{}", file(&d));
    // said once; a given size is no guess and counts anew
    let t = edit("mat Oak tex=https://open.org/moved size=1.5");
    assert!(!t.contains("licence") && !t.contains("guess") && t.contains("tex_repeat=2 "), "{t}");
    // who made it goes to the credits
    edit("mat Oak tex=https://open.org/oak.jpg by=\"Ann Lee\" licence=\"CC BY 4.0\" page=https://open.org/photo/1?from=me");
    let st = std::fs::read_to_string(d.join("PROJECT.kiln.md")).unwrap();
    assert!(st.contains("## Pictures\n- photo by Ann Lee, CC BY 4.0, https://open.org/photo/1\n"), "{st}");
    // a sky
    std::fs::write(d.join("hall.png"), picture(800, 400, image::ImageFormat::Png)).unwrap();
    std::fs::write(d.join("wide.png"), picture(900, 300, image::ImageFormat::Png)).unwrap();
    let t = edit("world pano=hall.png licence=CC0");
    assert!(t.contains("800x400") && t.contains("! too coarse for this lens: 800 wide"), "{t}");
    assert!(file(&d).contains("pano=\"assets/web/") && !file(&d).contains("hdri="));
    let t = edit("world pano=wide.png");
    assert!(t.contains("! not a full 360 picture: 900x300"), "{t}");
    // a film names what nobody knows the licence of, a still does not
    let t = ask(&mut s, "render", json!({"frames": "1..3", "res": "64x36"}));
    assert!(t.contains("! licence unknown, check before you publish: wide.png") && !t.contains("photo/1"), "{t}");
    let t = ask(&mut s, "render", json!({"frames": "1", "res": "64x36"}));
    assert!(!t.contains("licence"), "{t}");
    // nothing changes when a picture cannot be taken
    let was = file(&d);
    let (t, bad) = s.call("edit", &json!({"kiln": "mat Oak rough=0.3 tex=https://open.org/page"}));
    assert!(bad && t.contains("is a page, not a picture") && t.contains("direct link"), "{t}");
    assert_eq!(file(&d), was);
    std::fs::remove_dir_all(d).unwrap();
}

/// `jpg` with what a phone writes into it: which side is up (`turn`), where it was, and a film behind the picture.
fn phone(jpg: &[u8], turn: u8) -> Vec<u8> {
    let mut e = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
    e.extend([turn, 0, 0, 0, 0, 0, 0, 0]);
    e.extend(b"52.5200N 13.4050E");
    let mut b = vec![0xff, 0xd8, 0xff, 0xe1];
    b.extend((e.len() as u16 + 2).to_be_bytes());
    b.extend(e);
    b.extend(&jpg[2..]);
    b.extend(b"film 52.5200N");
    b
}

#[test]
fn what_a_phone_writes_into_a_photo_stays_out() {
    let (n, d) = (net(), folder("phone"));
    let has = |p: &Path| std::fs::read(p).unwrap().windows(7).any(|w| w == b"52.5200");
    let jpg = picture(300, 200, image::ImageFormat::Jpeg);
    for (name, turn, size) in [("up.jpg", 1, (300, 200)), ("side.jpg", 6, (200, 300))] {
        std::fs::write(d.join(name), phone(&jpg, turn)).unwrap();
        assert!(has(&d.join(name)));
        let t = web::take(name, &Default::default(), &n, &d, None, false).unwrap();
        assert!(!has(&d.join(&t.file)), "{name}");
        let i = image::open(d.join(&t.file)).unwrap();
        assert_eq!((i.width(), i.height()), size, "{name}");
        assert!(has(&d.join(name)), "the user's own file is not touched");
    }
    // not a pixel of the one that lay right was changed
    let t = web::take("up.jpg", &Default::default(), &n, &d, None, false).unwrap();
    assert_eq!(image::open(d.join(&t.file)).unwrap(), image::load_from_memory(&jpg).unwrap());
    // one that an older Kiln kept as it was is put right when it is used again
    std::fs::write(d.join(&t.file), phone(&jpg, 1)).unwrap();
    assert_eq!(web::take(&t.file, &Default::default(), &n, &d, None, false).unwrap().file, t.file);
    assert!(!has(&d.join(&t.file)));
    std::fs::remove_dir_all(d).unwrap();
}

/// A real photo of bark, darker on one side: evened by itself, one word keeps it, and a poster is left alone.
#[test]
fn a_surface_has_even_light() {
    let d = folder("even");
    let bark = include_bytes!("../../kiln-io/tests/fixtures/pine_bark.jpg");
    for f in ["a.jpg", "b.jpg"] {
        std::fs::write(d.join(f), bark).unwrap();
    }
    let mut s = server(&d, Net::Off);
    let mut edit = |k: &str| ask(&mut s, "edit", json!({"kiln": k}));
    let used = |d: &Path| {
        let k = std::fs::read_to_string(d.join("a.kiln")).unwrap();
        k.split('"').find(|p| p.starts_with("assets/web/") && p.contains("/photo")).unwrap().to_string()
    };
    let t = edit("mat Bark tex=a.jpg by=A licence=CC0");
    println!("{t}");
    assert!(t.contains("; evened ") && t.contains(" stops (even=off keeps them)") && !t.contains("uneven light"), "{t}");
    let f = used(&d);
    // a photo of bark is cut so that it repeats: made from the even one
    assert!(f.ends_with("/photo_even_bark_tile.jpg"), "{f}");
    // the photo itself stays, with its light
    let kept = std::fs::read(d.join(f.replace("_even_bark_tile", ""))).unwrap();
    assert_eq!(image::load_from_memory(&kept).unwrap(), image::load_from_memory(bark).unwrap());
    let t = edit("mat Bark tex=a.jpg even=off");
    assert!(!t.contains("evened") && t.contains("uneven light") && used(&d).ends_with("/photo_bark_tile.jpg"), "{t}");
    // no name of a material: only by order
    let t = edit("mat Poster tex=b.jpg");
    assert!(t.contains("Poster: photo") && t.contains("even=on evens its light"), "{t}");
    let t = edit("mat Poster tex=b.jpg even=on");
    assert!(t.contains("; evened "), "{t}");
    let (t, bad) = s.call("edit", &json!({"kiln": "mat Poster tex=b.jpg even=yes"}));
    assert!(bad && t.contains("even=off leaves the light"), "{t}");
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_surface_uses_as_many_pixels_as_it_needs() {
    let d = folder("px");
    std::fs::write(d.join("rock.jpg"), picture(3000, 1500, image::ImageFormat::Jpeg)).unwrap();
    let mut s = server(&d, Net::Off);
    let mut edit = |k: &str| ask(&mut s, "edit", json!({"kiln": k}));
    let file = || std::fs::read_to_string(d.join("a.kiln")).unwrap();
    // 1920 pixels show 2 x 1 x 36/50 m of the floor from 1 m away: 1333 per metre
    let t = edit("render res=1920x1080\ncam Cam lens=50 pos=0,0,1 rot=0,0,0\nmesh p plane size=4\nobj Floor mesh=p mat=M\nmat M tex=rock.jpg size=4");
    println!("{t}");
    assert!(t.contains("M: photo 3000x1500") && t.contains("used at 2048 px") && file().contains("/photo_2048.jpg"), "{t}");
    assert!(t.contains("! M: 512 px per m, Cam needs 2667 (1 m away)") && t.contains("px=4096 takes more"), "{t}");
    // the whole is kept, the small one stands for it
    let small = file().split('"').find(|p| p.contains("photo_2048")).unwrap().to_string();
    let t = edit(&format!("mat M tex={small} size=0.5 px=4096"));
    assert!(t.contains("photo 3000x1500") && !t.contains("used at") && file().contains("/photo.jpg"), "{t}");
    assert!(t.contains("M: 6000 px per m, Cam needs 2667 (1 m away)") && !t.contains("! M"), "{t}");
    // a picture that `uv=box` lays out in metres is as many metres as was said
    let t = edit("obj Floor uv=box,2\nmat M tex=rock.jpg size=0.5");
    assert!(t.contains("tex_repeat=4 (Floor uv=box,2)"), "{t}");
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_photo_gets_the_brightness_of_its_material() {
    let d = folder("bright");
    let png = |name: &str, f: &dyn Fn(u32) -> u8| image::RgbImage::from_fn(200, 200, |x, y| image::Rgb([f(y * 200 + x); 3])).save(d.join(name)).unwrap();
    // 0.44 linear on average
    png("a.png", &|i| if i % 2 == 0 { 170 } else { 180 });
    png("sun.png", &|i| if i < 2000 { 255 } else { 120 });
    let mut s = server(&d, Net::Off);
    let mut edit = |k: &str| ask(&mut s, "edit", json!({"kiln": k}));
    let base = |m: &str| -> f32 {
        let t = std::fs::read_to_string(d.join("a.kiln")).unwrap();
        let l = t.lines().find(|l| l.starts_with(&format!("mat {m} "))).unwrap().to_string();
        l.split("base=").nth(1).unwrap().split([',', ' ']).next().unwrap().parse().unwrap()
    };
    let t = edit("mat OldOak tex=a.png");
    assert!(t.contains("brightness 0.44 -> 0.22, halfway to oak (0.11): bright=off keeps it") && (base("OldOak") - 0.5).abs() < 0.02, "{t}");
    for l in ["mat OldOak tex=a.png bright=off", "mat PaintedOak tex=a.png", "mat Thing tex=a.png"] {
        let t = edit(l);
        assert!(!t.contains("brightness") && base(l.split(' ').nth(1).unwrap()) == 1.0, "{l}: {t}");
    }
    let t = edit("mat OldOak tex=a.png bright=0.22");
    assert!(t.contains("brightness 0.44 -> 0.22") && !t.contains("halfway") && (base("OldOak") - 0.5).abs() < 0.02, "{t}");
    // not more light than falls on it
    let t = edit("mat OldOak tex=a.png bright=0.9");
    assert!(t.contains("as far as its bright spots allow") && base("OldOak") < 2.0, "{t}");
    let t = edit("mat OldOak tex=a.png base=0.5,0.4,0.3");
    assert!(!t.contains("brightness") && base("OldOak") == 0.5, "{t}");
    // burnt: no surface, but a label may be white
    let (t, bad) = s.call("edit", &json!({"kiln": "mat Brick tex=sun.png"}));
    assert!(bad && t.contains("5% of this photo is burnt to white") && t.contains("softer light"), "{t}");
    let t = ask(&mut s, "edit", json!({"kiln": "mat Label tex=sun.png"}));
    assert!(t.contains("5% burnt to white"), "{t}");
    for (l, why) in [("bright=2", "bad bright=2"), ("px=9000", "bad px=9000"), ("bright=0.2 base=1,0,0", "one of them")] {
        let (t, bad) = s.call("edit", &json!({"kiln": format!("mat Thing tex=a.png {l}")}));
        assert!(bad && t.contains(why), "{l}: {t}");
    }
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_360_photo_is_cleaned_and_keeps_its_size() {
    let d = folder("round");
    let has = |p: &Path| std::fs::read(p).unwrap().windows(7).any(|w| w == b"52.5200");
    std::fs::write(d.join("place.jpg"), phone(&picture(2400, 1200, image::ImageFormat::Jpeg), 1)).unwrap();
    let mut s = server(&d, Net::Off);
    let used = |key: &str| {
        let t = std::fs::read_to_string(d.join("a.kiln")).unwrap();
        d.join(t.split(&format!("{key}=\"")).nth(1).unwrap().split('"').next().unwrap())
    };
    // as a surface first: that one is smaller
    ask(&mut s, "edit", json!({"kiln": "mat Dome tex=place.jpg"}));
    assert!(used("base_tex").ends_with("photo_2048.jpg") && !has(&used("base_tex")));
    let small = used("base_tex").strip_prefix(&d).unwrap().to_str().unwrap().to_string();
    for from in ["place.jpg", &small] {
        let t = ask(&mut s, "edit", json!({"kiln": format!("world pano={from}")}));
        let p = used("pano");
        assert!(t.contains("2400x1200") && image::image_dimensions(&p).unwrap() == (2400, 1200), "{t}");
        assert!(!has(&p), "{}", p.display());
        ask(&mut s, "edit", json!({"kiln": "world pano=none"}));
    }
    // px= is for surfaces
    let (t, e) = s.call("edit", &json!({"kiln": "world pano=place.jpg px=1024"}));
    assert!(e && t.contains("unknown key 'px' for world"), "{t}");
    assert!(!std::fs::read_to_string(d.join("a.kiln")).unwrap().contains("px="));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn realism_gives_words_to_search_for_until_a_photo_is_there() {
    let d = folder("words");
    std::fs::write(d.join("moss.jpg"), picture(1200, 1200, image::ImageFormat::Jpeg)).unwrap();
    let mut s = server(&d, Net::Off);
    ask(&mut s, "edit", json!({"kiln": "mesh p plane size=12\nobj Clearing mesh=p mat=MossyGround\nmat MossyGround { base = mix(#234010, #41552a, noise(pos, 0.3).fac) }"}));
    let look = |s: &mut Server| ask(s, "inspect", json!({"what": "realism"}));
    let t = look(&mut s);
    println!("{t}");
    assert!(t.contains("photo: MossyGround (") && t.contains("only noise") && t.contains("\"mossy ground clearing texture from above\""), "{t}");
    ask(&mut s, "edit", json!({"kiln": "rm mat MossyGround\nmat MossyGround tex=moss.jpg size=2\nobj Clearing mat=MossyGround"}));
    let t = look(&mut s);
    assert!(!t.contains("photo:"), "{t}");
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_photo_as_bark_closes_round_the_trunk() {
    let d = folder("bark");
    std::fs::write(d.join("photo.jpg"), picture(600, 600, image::ImageFormat::Jpeg)).unwrap();
    let mut s = server(&d, net());
    let mut edit = |k: &str| ask(&mut s, "edit", json!({ "kiln": k }));
    let t = edit("add part=tree name=Old kind=oak detail=far at=0,0,0");
    assert!(t.contains("oak_bark"), "{t}");
    // 1.5 m of trunk is 2.5 photos of 0.6 m: only whole ones have no seam
    let t = edit("mat oak_bark tex=photo.jpg size=0.6");
    assert!(t.contains("tex_repeat=3 (Old bark, 1.5 m round, grain up)"), "{t}");
    let t = edit("mat Mine tex=photo.jpg size=1.6\nadd part=trunk name=Pole detail=far at=3,0,0 mat.bark=Mine");
    assert!(t.contains("tex_repeat=1 (Pole bark"), "{t}");
    let k = std::fs::read_to_string(d.join("a.kiln")).unwrap();
    let line = |n: &str| k.lines().find(|l| l.starts_with(n)).unwrap_or("").to_string();
    // the photo's own relief, not that of the bark it takes the place of
    let mat = line("mat oak_bark");
    assert!(!mat.contains("assets/parts/bark-") && mat.contains("base_tex_xf=0,0,0,3,3"), "{mat}");
    std::fs::remove_dir_all(&d).ok();
}

/// A film made of strips names what nobody knows the licence of too: a picture strip, this scene, a scene in another folder.
#[test]
fn a_film_of_strips_names_unknown_licences() {
    let d = folder("strips");
    let put = |at: &str, id: &str, credit: &str| {
        let p = d.join(at).join("assets/web").join(id);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("CREDIT.txt"), credit).unwrap();
        std::fs::write(p.join("photo.png"), picture(64, 36, image::ImageFormat::Png)).unwrap();
    };
    put("", "a1", "photo by unknown, licence unknown, a.png\n");
    put("", "b2", "photo by Ann, CC0, b.png\n");
    put("", "c3", "photo by unknown, licence unknown, c.png\n");
    put("other", "d4", "photo by unknown, licence unknown, d.png\n");
    std::fs::write(d.join("other/shot.kiln"), "kiln 1\nscene shot\nmat M base_tex=\"assets/web/d4/photo.png\"\n").unwrap();
    let said = |strips: &str| {
        let t = format!("kiln 1\nscene own\nmat M base_tex=\"assets/web/c3/photo.png\"\n{strips}\n");
        let q = kiln_lang::seq::parse_doc(&t).unwrap_or_else(|e| panic!("{e:?}")).seq;
        web::unknown(&web::strips(&d, &t, &q))
    };
    let pic = |id: &str| format!("strip {id} image=\"assets/web/{id}/photo.png\" frames=1..3");
    assert_eq!(said(&pic("b2")), None, "this scene is in no strip");
    assert_eq!(said(&pic("a1")).unwrap(), "! licence unknown, check before you publish: a.png");
    assert!(said("strip s scene=own frames=1..3").unwrap().ends_with(": c.png"));
    assert!(said("strip s scene=\"other/shot.kiln\" frames=1..3").unwrap().ends_with(": d.png"));

    // and the reply of the render says it (seqrender.rs needs the renderer)
    #[cfg(feature = "render")]
    {
    std::fs::write(d.join("own.kiln"), format!("kiln 1\nscene own\n{}\n", pic("a1"))).unwrap();
    let mut s = server(&d, Net::Off);
    ask(&mut s, "scene", json!({"open": "own.kiln"}));
    let t = ask(&mut s, "render", json!({"frames": "1..3", "res": "64x36", "wait": true}));
    assert!(t.contains("! licence unknown, check before you publish: a.png"), "{t}");
    }
    std::fs::remove_dir_all(d).unwrap();
}

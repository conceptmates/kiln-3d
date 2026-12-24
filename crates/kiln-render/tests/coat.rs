//! The clear coat's pictures (`clearcoat_tex`, `clearcoat_rough_tex`, `clearcoat_normal_tex`): where a picture says how much
//! coat there is, the surface looks as with that number. Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it
//! on an otherwise idle GPU.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 64;

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            None
        }
    }
}

fn dir() -> std::path::PathBuf {
    let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("coat");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A picture of 2 x 1 pixels, left and right.
fn picture(name: &str, px: [[u8; 3]; 2]) {
    let rgb: Vec<u8> = px.concat();
    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp).encode(&rgb, 2, 1, image_webp::ColorType::Rgb8).unwrap();
    std::fs::write(dir().join(name), webp).unwrap();
}

/// A black board seen from above, `keys` on its coat, under a wide lamp that it mirrors into the camera.
fn draw(s: &mut Session, r: &RenderRequest, keys: &str) -> Frame {
    let base = if keys.contains("base=") { "" } else { "base=0,0,0" };
    let t = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=0,0,0 reflect=0\n\
         mat board {base} rough=1 specular=0 {keys}\nmesh board plane size=2\nobj board mesh=board mat=board\n\
         light over area power=60 size=2.2,2.2 pos=0,0,5 rot=0,0,0\ncam C fov=24 pos=0,0,4 rot=0,0,0\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(dir())).unwrap();
    s.render(r).unwrap()
}

/// Mean linear green of the left and the right half, without the middle and the rim.
fn halves(f: &Frame) -> [f64; 2] {
    [8..24, 40..56].map(|xs| {
        let px = (16..48).flat_map(|y| xs.clone().map(move |x| f64::from(f.rgba[((y * N + x) * 4) as usize + 1]) / 255.0));
        px.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }).sum::<f64>() / 512.0
    })
}

#[test]
fn a_picture_says_how_much_coat_and_how_rough() {
    let Some(mut s) = session() else { return };
    // glTF: the weight is in red, the roughness in green
    picture("weight.webp", [[255, 0, 0], [0, 255, 0]]);
    picture("rough.webp", [[255, 51, 0], [0, 255, 0]]);
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) };
    for (mode, r) in [("fast", RenderRequest::fast_final(N, N, 16)), ("pt", pt)] {
        let near = |a: f64, b: f64| (a - b).abs() < 0.004 + 0.06 * b;
        // the filter mixes the two pixels in the middle only
        let tex = |k: &str, f: &str| format!("{k}=\"{f}\" {k}_filter=nearest");
        let mut of = |keys: &str| halves(&draw(&mut s, &r, keys));
        let (coat, bare) = (of("clearcoat=1 clearcoat_rough=0.3"), of("clearcoat=0"));
        assert!(coat[0] > 0.02 && bare[0] < 0.002, "{mode}: the coat is what shines, {coat:?} {bare:?}");
        let v = of(&format!("clearcoat=1 clearcoat_rough=0.3 {}", tex("clearcoat_tex", "weight.webp")));
        assert!(near(v[0], coat[0]) && v[1] < 0.004, "{mode} clearcoat_tex: {v:?}, a whole coat {coat:?}");
        let (smooth, dull) = (of("clearcoat=1 clearcoat_rough=0.16"), of("clearcoat=1 clearcoat_rough=0.8"));
        assert!(smooth[0] > 1.5 * dull[0], "{mode}: {smooth:?} {dull:?}");
        let v = of(&format!("clearcoat=1 clearcoat_rough=0.8 {}", tex("clearcoat_rough_tex", "rough.webp")));
        assert!(near(v[0], smooth[0]) && near(v[1], dull[1]), "{mode} clearcoat_rough_tex: {v:?}, smooth {smooth:?}, dull {dull:?}");
    }
}

#[test]
fn a_picture_turns_the_coat_only() {
    let Some(mut s) = session() else { return };
    // left as the board lies, right turned far away from the lamp; the coat mirrors nothing there
    picture("turned.webp", [[128, 128, 255], [250, 128, 160]]);
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) };
    for (mode, r) in [("fast", RenderRequest::fast_final(N, N, 16)), ("pt", pt)] {
        let mut of = |keys: &str| halves(&draw(&mut s, &r, keys));
        let coat = of("clearcoat=1 clearcoat_rough=0.2");
        let v = of("clearcoat=1 clearcoat_rough=0.2 clearcoat_normal_tex=\"turned.webp\" clearcoat_normal_tex_filter=nearest");
        assert!((v[0] - coat[0]).abs() < 0.004 + 0.08 * coat[0], "{mode}: flat {v:?}, without a picture {coat:?}");
        assert!(v[1] < 0.3 * coat[1], "{mode}: turned {v:?}, without a picture {coat:?}");
        // what is under the coat stays as it is
        let base = "base=0.5,0.5,0.5 clearcoat=0";
        let (a, b) = (of(base), of(&format!("{base} clearcoat_normal_tex=\"turned.webp\"")));
        assert!((a[1] - b[1]).abs() < 0.004 + 0.02 * a[1], "{mode}: under it {a:?} {b:?}");
    }
}

//! Textures are read as the scene says: `base_tex_filter=nearest`, `base_tex_wrap=clamp|mirror` (jolteon m18), and
//! their dark tones are those of the file (k145). Needs a Vulkan
//! ray-query or Metal GPU; skips without one unless `KILN_REQUIRE_GPU=1`.
use kiln_render::{Assets, RenderRequest, Session};

const R: u32 = 96;

/// The middle row of a wall that fills the picture, lit by the world only: the picture `two.webp` in `dir` is its colour, unless `keys` use it.
fn row(s: &mut Session, dir: &std::path::Path, keys: &str, req: &RenderRequest) -> Vec<[u8; 3]> {
    wall(s, dir, keys, req)[(R / 2 * R) as usize..][..R as usize].to_vec()
}

fn wall(s: &mut Session, dir: &std::path::Path, keys: &str, req: &RenderRequest) -> Vec<[u8; 3]> {
    let colour = if keys.contains("two.webp") { "" } else { "base_tex=\"two.webp\"" };
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..0\nrender view=Standard\nworld color=1,1,1\nmat m {keys} rough=1 spec=0 {colour}\n\
         mesh p plane size=2 mat=m\nobj P mesh=p rot=90,0,0\ncam Cam ortho=2 pos=0,-3,0 rot=90,0,0\n"
    );
    let scene = kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}"));
    let id = s.load(&scene, &mut Assets::new(dir)).expect("load");
    let f = s.render_frame(0, req).expect("render").rgba;
    s.unload(id).expect("unload");
    f.as_chunks::<4>().0.iter().map(|c| [c[0], c[1], c[2]]).collect()
}

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(_) => {
            kiln_skip::skip("no GPU");
            None
        }
    }
}

/// A folder with a picture one pixel high, for [`row`].
fn picture(name: &str, rgb: &[u8]) -> std::path::PathBuf {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp).encode(rgb, (rgb.len() / 3) as u32, 1, image_webp::ColorType::Rgb8).unwrap();
    std::fs::write(dir.join("two.webp"), webp).unwrap();
    dir
}

/// What shines as its picture says is as dark in the film as in the file, tone by tone.
#[test]
fn dark_tones_are_those_of_the_file() {
    let Some(mut s) = session() else { return };
    let tones = [4u8, 11, 14, 20, 30, 45, 70, 180];
    let dir = picture("tones", &tones.map(|t| [t, 255 - t, t]).concat());
    for req in [RenderRequest::fast(R, R), RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(R, R, 16) }] {
        let v = row(&mut s, &dir, "base=1,1,1 unlit=true base_tex_filter=nearest", &req);
        for (k, t) in tones.into_iter().enumerate() {
            let c = v[(2 * k + 1) * R as usize / (2 * tones.len())];
            assert!(c[0].abs_diff(t) <= 1 && c[1].abs_diff(255 - t) <= 1 && c[2].abs_diff(t) <= 1, "{:?} {t}: {c:?}", req.mode);
        }
    }
}

#[test]
fn filter_and_wrap_are_the_scenes() {
    let Some(mut s) = session() else { return };
    let dir = picture("textures", &[255, 0, 0, 0, 0, 255]);
    let red = |c: [u8; 3]| c[0] > 180 && c[2] < 40;
    let blue = |c: [u8; 3]| c[2] > 180 && c[0] < 40;
    for req in [RenderRequest::fast(R, R), RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(R, R, 16) }] {
        let m = req.mode;
        let mixed = |v: &[[u8; 3]]| v.iter().filter(|c| !red(**c) && !blue(**c)).count();
        let linear = row(&mut s, &dir, "", &req);
        assert!(mixed(&linear) > 20, "{m:?} linear blends: {linear:?}");
        let near = row(&mut s, &dir, "base_tex_filter=nearest", &req);
        assert!(mixed(&near) <= 2, "{m:?} nearest does not: {near:?}");
        assert!(red(near[R as usize / 2 - 4]) && blue(near[R as usize / 2 + 4]), "{m:?} {near:?}");
        // three pictures side by side: repeat r b r b r b, clamp r r r b b b, mirror b r r b b r
        for (wrap, want) in [("repeat", "rbrbrb"), ("clamp", "rrrbbb"), ("mirror", "brrbbr")] {
            let v = row(&mut s, &dir, &format!("base_tex_filter=nearest base_tex_wrap={wrap} base_tex_xf=-1,0,0,3,1"), &req);
            let got: String = (0..6).map(|k| v[(2 * k + 1) * R as usize / 12]).map(|c| if red(c) { 'r' } else if blue(c) { 'b' } else { '?' }).collect();
            assert_eq!(got, want, "{m:?} {wrap}");
        }
    }
}

/// A turn is counter-clockwise as the picture lies, as in glTF and Blender (k189): of red left and blue right, the wall shows red
/// above and blue below after a quarter.
#[test]
fn a_turned_picture_lies_as_in_gltf() {
    let Some(mut s) = session() else { return };
    let dir = picture("turned", &[255, 0, 0, 0, 0, 255]);
    for req in [RenderRequest::fast(R, R), RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(R, R, 16) }] {
        let shines = "base=0,0,0 emit=1,1,1 emit_tex=\"two.webp\" emit_tex_filter=nearest emit_tex_xf=0,0,90,1,1";
        for mat in ["base_tex_filter=nearest base_tex_xf=0,0,90,1,1", "{ base = base*1 } base_tex_filter=nearest base_tex_xf=0,0,90,1,1", shines] {
            let v = wall(&mut s, &dir, mat, &req);
            let at = |x: u32, y: u32| v[(y * R + x) as usize];
            for x in [R / 8, R / 2, R * 7 / 8] {
                let (up, down) = (at(x, R / 4), at(x, R * 3 / 4));
                assert!(up[0] > 180 && up[2] < 40 && down[2] > 180 && down[0] < 40, "{:?} {mat} {x}: {up:?} {down:?}", req.mode);
            }
        }
    }
}

/// Joints one and two pixels wide between dark red bricks, each half on its neighbour's pixel: the built-in denoiser leaves them as
/// grey as they are.
#[test]
fn thin_joints_keep_their_colour() {
    let Some(mut s) = session() else { return };
    const FINE: usize = 8; // colours per pixel
    for wide in [1usize, 2] {
        let joint = |x: usize| (x + FINE / 2) % (12 * FINE) < wide * FINE;
        let dir = picture(&format!("joints{wide}"), &(0..R as usize * FINE).flat_map(|x| if joint(x) { [150, 150, 150] } else { [120, 30, 22] }).collect::<Vec<u8>>());
        let mut hue = |denoise, spp| {
            let v = row(&mut s, &dir, "base=1,1,1 base_tex_filter=nearest", &RenderRequest { denoise, ..RenderRequest::pt(R, R, spp) });
            // green and blue against red, in the pixels that a joint touches
            let at: Vec<_> = (6..R as usize - 6).filter(|x| (0..FINE).any(|k| joint(x * FINE + k))).map(|x| v[x].map(f64::from)).collect();
            assert!(at.len() > 10);
            [1, 2].map(|c| at.iter().map(|p| p[c] / p[0]).collect::<Vec<_>>())
        };
        let (own, truth) = (hue(kiln_ir::Denoise::Kiln, 64), hue(kiln_ir::Denoise::Off, 1024));
        for c in 0..2 {
            let off = own[c].iter().zip(&truth[c]).map(|(a, b)| (a / b - 1.0).abs()).fold(0.0, f64::max);
            eprintln!("joints of {wide} pixels, {}: {off:.3} off", ["green", "blue"][c]);
            assert!(off < 0.01, "joints of {wide} pixels, {}: {off:.3} off: {:.2?} instead of {:.2?}", ["green", "blue"][c], own[c], truth[c]);
        }
    }
}

//! Two sheets at one place, wound both ways, with ONE normal (leaves and paper of many free models): the picture may not
//! depend on which of the two a ray meets. Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it on an
//! otherwise idle GPU.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};
use std::fmt::Write;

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

/// The two triangles of a square, seen from its normal: wound with it, and against it.
const WITH: [u32; 6] = [0, 1, 2, 0, 2, 3];
const AGAINST: [u32; 6] = [0, 2, 1, 0, 3, 2];

/// A glTF file with one square of 1.5 m that lies flat, its four normals up, and the triangles `sheets`.
fn square(name: &str, sheets: &[[u32; 6]]) -> String {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("twins");
    std::fs::create_dir_all(&dir).unwrap();
    let mut b: Vec<u8> = Vec::new();
    // glTF: y is up, so the square's corners go round its normal
    for p in [[-0.75f32, 0.0, 0.75], [0.75, 0.0, 0.75], [0.75, 0.0, -0.75], [-0.75, 0.0, -0.75]] {
        b.extend(p.iter().flat_map(|v| v.to_le_bytes()));
    }
    for _ in 0..4 {
        b.extend([0.0f32, 1.0, 0.0].iter().flat_map(|v| v.to_le_bytes()));
    }
    let n = sheets.len() * 6;
    b.extend(sheets.iter().flatten().flat_map(|i| i.to_le_bytes()));
    std::fs::write(dir.join(format!("{name}.bin")), &b).unwrap();
    let mut j = String::from(r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"#);
    let _ = write!(
        j,
        r#""meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}},"indices":2}}]}}],
"buffers":[{{"uri":"{name}.bin","byteLength":{len}}}],
"bufferViews":[{{"buffer":0,"byteLength":48}},{{"buffer":0,"byteOffset":48,"byteLength":48}},{{"buffer":0,"byteOffset":96,"byteLength":{il}}}],
"accessors":[{{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[-0.75,0,-0.75],"max":[0.75,0,0.75]}},
{{"bufferView":1,"componentType":5126,"count":4,"type":"VEC3"}},{{"bufferView":2,"componentType":5125,"count":{n},"type":"SCALAR"}}]}}"#,
        len = b.len(),
        il = n * 4
    );
    std::fs::write(dir.join(format!("{name}.gltf")), j).unwrap();
    format!("mesh card from \"{name}.gltf#mesh:@0\" mat=card")
}

fn draw(s: &mut Session, r: &RenderRequest, rest: &str) -> Frame {
    let t = format!("kiln 1\nscene t\nrender res={N}x{N} view=Standard\ncam C pos=0,0,4 rot=0,0,0\n{rest}\n");
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("twins");
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(dir)).unwrap();
    s.render(r).unwrap()
}

/// Mean linear colour of the middle 24 x 24 pixels.
fn mean(f: &Frame) -> [f64; 3] {
    let mut c = [0.0; 3];
    for y in N / 2 - 12..N / 2 + 12 {
        for x in N / 2 - 12..N / 2 + 12 {
            for (k, c) in c.iter_mut().enumerate() {
                let v = f64::from(f.rgba[((y * N + x) * 4) as usize + k]) / 255.0;
                *c += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            }
        }
    }
    c.map(|c| c / 576.0)
}

fn modes() -> [(&'static str, RenderRequest); 2] {
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) };
    [("pt", pt), ("fast", RenderRequest::fast_final(N, N, 16))]
}

/// Both orders, seen from both sides: a card that always takes the first or the last of two hits at one distance, or the one
/// that faces the ray, meets the wrong sheet in at least one of the four.
#[test]
fn two_sheets_with_one_normal_look_like_one() {
    let Some(mut s) = session() else { return };
    let one = square("one", &[WITH]);
    let mut bad = vec![];
    let ground = "mesh ground plane size=9\nobj Ground mesh=ground mat=ground pos=0,0,-0.05\nmat ground base=0.2,0.05,0.02 rough=1 specular=0";
    for (what, mat, light) in [
        ("a mat leaf in the sun", "mat card base=0.8,0.5,0.1 rough=1 specular=0", "light L sun strength=2 rot=40,0,0"),
        ("a shiny leaf in the sun", "mat card base=0.4,0.5,0.1 rough=0.4 specular=0.5", "light L sun strength=2 rot=40,0,0"),
        (
            "a leaf with light from behind",
            "mat card base=0.1,0.1,0.9 rough=1 specular=0 translucency=1 translucency_color=0.8,0.4,0.2",
            "light L sun strength=2 rot=160,0,0",
        ),
    ] {
        let under = if what.contains("behind") { "" } else { ground };
        for (mode, r) in &modes() {
            for (side, turn) in [("above", 0), ("below", 180)] {
                let rest = |mesh: &str| {
                    format!("world color=1,1,1 strength=0.2\n{mesh}\nobj Card mesh=card rot={turn},0,0\n{mat}\n{light}\n{under}")
                };
                let mut look = |mesh: &str| mean(&draw(&mut s, r, &rest(mesh)));
                let a = look(&one);
                let (b, c) = (look(&square("twins", &[WITH, AGAINST])), look(&square("twins_other_order", &[AGAINST, WITH])));
                let off = |p: [f64; 3], q: [f64; 3]| (0..3).map(|k| (p[k] - q[k]).abs()).fold(0.0, f64::max);
                let most = 0.01 + 0.02 * a[0];
                assert!(a[0] > 0.02, "{what}, {mode}, seen from {side}: the card is lit ({a:.3?})");
                // in `fast` light from behind is tinted by each sheet it comes through, so two are darker than one
                let like_one = off(a, b) < most || (*mode == "fast" && what.contains("behind"));
                let said = format!("{what}, {mode}, {side}: one sheet {a:.3?}, two {b:.3?}, in the other order {c:.3?}");
                eprintln!("{said}");
                if off(b, c) >= most || !like_one {
                    bad.push(said);
                }
            }
        }
    }
    assert!(bad.is_empty(), "two sheets are not like one, or not the same in both orders:\n{}", bad.join("\n"));
}

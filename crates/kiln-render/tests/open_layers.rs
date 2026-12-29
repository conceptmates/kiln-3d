//! Sheen, coloured coat, thin film and rough matt surfaces (jolteon patch k223) against Blender Cycles. Needs a GPU
//! (skips without one unless `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 64;
const SKY: &str = "world color=1,1,1 strength=0.7";
const SUN: &str = "world color=0,0,0 strength=0\nlight L sun strength=2 rot=40,0,0";

/// Mean linear colour of the middle of the ball, and of a ring near its rim.
fn parts(f: &Frame) -> [[f64; 3]; 2] {
    let mut sum = [[0.0; 3]; 2];
    let mut n = [0.0; 2];
    for y in 0..N {
        for x in 0..N {
            let r = (f64::from(x) - 31.5).hypot(f64::from(y) - 31.5) / (32.0 / 1.1);
            let k = if r < 0.2 { 0 } else if r > 0.8 && r < 0.92 { 1 } else { continue };
            n[k] += 1.0;
            for (c, s) in sum[k].iter_mut().enumerate() {
                let v = f64::from(f.rgba[((y * N + x) * 4) as usize + c]) / 255.0;
                *s += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            }
        }
    }
    [0, 1].map(|k| sum[k].map(|s| s / n[k]))
}

/// Name, light, material, and the two colours in Cycles (kiln render --mode blender --engine cycles --spp 512).
type Case = (&'static str, &'static str, &'static str, [[f64; 3]; 2]);
const CASES: &[Case] = &[
    (
        "sheen_sky",
        SKY,
        "base=0.1,0.1,0.1 rough=1 specular=0 sheen=1 sheen_rough=0.3",
        [[0.0705, 0.0705, 0.0705], [0.0856, 0.0858, 0.0856]],
    ),
    (
        "sheen_sun",
        SUN,
        "base=0.1,0.1,0.1 rough=1 specular=0 sheen=0.8 sheen_rough=0.5 sheen_color=1,0.5,0.2",
        [[0.0524, 0.0498, 0.0483], [0.0524, 0.0378, 0.0289]],
    ),
    (
        "matte_sun",
        SUN,
        "base=0.8,0.5,0.2 rough=1 specular=0 diffuse_rough=1",
        [[0.3793, 0.2172, 0.0799], [0.2873, 0.1733, 0.0671]],
    ),
    (
        "coat_sky",
        SKY,
        "base=0.8,0.8,0.8 rough=1 specular=0 clearcoat=1 clearcoat_rough=0.1 clearcoat_color=1,0.5,0.2 clearcoat_ior=1.8",
        [[0.5713, 0.3136, 0.1594], [0.5792, 0.3156, 0.1739]],
    ),
    (
        "film_metal",
        SKY,
        "base=0.8,0.8,0.8 metal=1 rough=0.3 film=400 film_ior=1.4",
        [[0.5550, 0.5521, 0.4653], [0.4456, 0.5113, 0.5501]],
    ),
    (
        "film_dark",
        SKY,
        "base=0,0,0 rough=0.2 film=300 film_ior=2",
        [[0.0139, 0.0802, 0.1210], [0.1315, 0.0697, 0.1654]],
    ),
    (
        "film_sun",
        SUN,
        "base=0.8,0.8,0.8 metal=1 rough=0.5 film=500 film_ior=1.33",
        [[0.3421, 0.2995, 0.3380], [0.0325, 0.0280, 0.0321]],
    ),
    (
        "all_sky",
        SKY,
        "base=0.6,0.3,0.1 rough=0.5 clearcoat=1 clearcoat_rough=0.2 clearcoat_color=0.9,0.7,0.5 sheen=0.5 film=350 film_ior=1.7 diffuse_rough=0.5",
        [[0.3682, 0.1750, 0.0897], [0.4295, 0.2352, 0.1619]],
    ),
];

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

#[test]
fn layers_look_as_in_cycles() {
    let Some(mut s) = session() else { return };
    let mut bad = vec![];
    for (name, light, mat, want) in CASES {
        let t = format!(
            "kiln 1\nscene t\nrender res={N}x{N} view=Standard\n{light}\nmesh ball sphere r=0.5 seg=64 rings=32\n\
             cam C pos=0,0,5 rot=0,0,0 ortho=1.1\nmat m {mat}\nobj B mesh=ball mat=m\n"
        );
        s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
            .unwrap();
        let pt = RenderRequest {
            denoise: Denoise::Off,
            ..RenderRequest::pt(N, N, 256)
        };
        // measured apart: `pt` up to 7 %, `fast` up to 12 %
        for (mode, r, part) in [("pt", pt, 0.06), ("fast", RenderRequest::fast_final(N, N, 32), 0.14)] {
            let got = parts(&s.render(&r).unwrap());
            let far = (0..6).any(|i| {
                let (g, w) = (got[i / 3][i % 3], want[i / 3][i % 3]);
                (g - w).abs() > 0.008 + part * w
            });
            if far {
                bad.push(format!("{name} {mode}: {got:.4?}, Cycles {want:.4?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A graph on a material changes what it says and nothing else: the coat's colour, the film and the rough matt surface stay. `pt` left them
/// out until k226.
#[test]
fn a_graph_keeps_the_layers() {
    let Some(mut s) = session() else { return };
    let layers = "rough=0.5 clearcoat=1 clearcoat_rough=0.2 clearcoat_color=1,0.5,0.2 clearcoat_ior=1.8 film=350 film_ior=1.7 diffuse_rough=0.8";
    let mut bad = vec![];
    for light in [SKY, SUN] {
        let mut ball = |mat: &str, req: &RenderRequest| {
            let t = format!(
                "kiln 1\nscene t\nrender res={N}x{N} view=Standard\n{light}\nmesh ball sphere r=0.5 seg=64 rings=32\n\
                 cam C pos=0,0,5 rot=0,0,0 ortho=1.1\nmat m {mat}\nobj B mesh=ball mat=m\n"
            );
            s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
            parts(&s.render(req).unwrap())
        };
        let pt = RenderRequest {
            denoise: Denoise::Off,
            ..RenderRequest::pt(N, N, 256)
        };
        for (mode, r) in [("pt", pt), ("fast", RenderRequest::fast_final(N, N, 32))] {
            let plain = ball(&format!("base=0.8,0.5,0.2 {layers}"), &r);
            let graph = ball(&format!("{{ base = vec(0.8,0.5,0.2)+obj*0 }} {layers}"), &r);
            let bare = ball("{ base = vec(0.8,0.5,0.2)+obj*0 } rough=0.5 clearcoat=1 clearcoat_rough=0.2", &r);
            let far = |b: [[f64; 3]; 2]| (0..6).map(|i| (plain[i / 3][i % 3] - b[i / 3][i % 3]).abs()).fold(0.0, f64::max);
            eprintln!("{mode}: with a graph off by {:.4}, without the layers by {:.4}", far(graph), far(bare));
            if far(graph) > 0.01 || far(bare) < 0.03 {
                bad.push(format!("{mode} {light}: {plain:.4?}, with a graph {graph:.4?}, without the layers {bare:.4?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

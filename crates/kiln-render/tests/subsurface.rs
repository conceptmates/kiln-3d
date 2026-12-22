//! Subsurface scattering (`mat subsurface=`). Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it
//! through the GPU lock (`timed.sh`).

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

fn render(s: &mut Session, req: &RenderRequest, world: f32, rest: &str) -> Frame {
    let t = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=1,1,1 strength={world}\n\
         mesh ball sphere r=0.02 segments=64 rings=32\nmesh box cube size=0.04\ncam C pos=0,0,0.2 rot=0,0,0 lens=100\n{rest}\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
    s.render(req).unwrap()
}

/// Mean linear colour of the middle 11 x 11 pixels.
fn mean(f: &Frame) -> [f64; 3] {
    let mut c = [0.0; 3];
    for y in N / 2 - 5..=N / 2 + 5 {
        for x in N / 2 - 5..=N / 2 + 5 {
            for (k, c) in c.iter_mut().enumerate() {
                let v = f64::from(f.rgba[((y * N + x) * 4) as usize + k]) / 255.0;
                *c += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            }
        }
    }
    c.map(|c| c / 121.0)
}

fn modes() -> [(&'static str, RenderRequest); 2] {
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) };
    [("pt", pt), ("fast", RenderRequest::fast_final(N, N, 32))]
}

/// `got` is within `rel` of Blender Cycles (kiln render --mode blender --engine cycles --spp 1024 of the same scene).
fn near(what: &str, name: &str, got: [f64; 3], cycles: [f64; 3]) {
    eprintln!("{what} {name}: {got:.4?}, Cycles {cycles:.4?}");
    let (rel, abs) = if name == "pt" { (0.05, 0.004) } else { (0.12, 0.012) };
    for (g, c) in got.iter().zip(cycles) {
        assert!((g - c).abs() < rel * c + abs, "{what} {name}: {got:.4?} instead of {cycles:.4?}");
    }
}

/// A ball under an even white sky: near the base colour, brighter where light crosses the whole body.
#[test]
fn a_ball_under_an_even_sky_is_as_bright_as_in_cycles() {
    let Some(mut s) = session() else { return };
    for (name, req) in modes() {
        for (r, cycles) in [
            ("0.0005,0.0005,0.0005", [0.7087, 0.4108, 0.1502]),
            ("0.0028,0.00105,0.00034", [0.8132, 0.4269, 0.1511]),
        ] {
            let m = format!("mat m base=0.8,0.5,0.2 rough=1 specular=0 subsurface=1 subsurface_radius={r}\nobj B mesh=ball mat=m");
            near(&format!("ball {r}"), name, mean(&render(&mut s, &req, 0.9, &m)), cycles);
        }
    }
}

/// Light from behind comes through a thin plate, red furthest, and not through a thick one; a thin plate sends less back.
#[test]
fn a_plate_glows_by_its_thickness_as_in_cycles() {
    let Some(mut s) = session() else { return };
    let (back, front) = ("light L sun strength=3 rot=180,0,0", "light L sun strength=3 rot=0,0,0");
    for (name, req) in modes() {
        let mut plate = |mm: f32, w: f32, world: f32, light: &str| {
            let (z, d) = (-mm / 2000.0, mm / 40.0);
            let m = format!("mat m base=0.8,0.5,0.38 rough=1 specular=0 subsurface={w}\nobj P mesh=box mat=m pos=0,0,{z} scale=2,2,{d}\n{light}");
            mean(&render(&mut s, &req, world, &m))
        };
        near("1 mm, sun behind", name, plate(1.0, 1.0, 0.0, back), [0.8115, 0.5838, 0.1642]);
        near("4 mm, sun behind", name, plate(4.0, 1.0, 0.0, back), [0.5283, 0.1444, 0.0005]);
        near("1 mm, sun in front", name, plate(1.0, 1.0, 0.0, front), [0.1448, 0.2580, 0.3020]);
        near("1 mm, sky", name, plate(1.0, 1.0, 0.9, ""), [0.8950, 0.7898, 0.4385]);
        let (thick, plain) = (plate(150.0, 1.0, 0.0, back), plate(1.0, 0.0, 0.0, back));
        assert!(thick[0] < 0.004 && plain[0] < 1e-4, "{name}: {thick:?} {plain:?}");
    }
}

/// Weight 0 leaves every pixel as it was.
#[test]
fn weight_zero_changes_nothing() {
    let Some(mut s) = session() else { return };
    let light = "light L area power=0.1 size=0.05,0.05 pos=0.1,0,0.15 rot=0,35,0\nobj B mesh=ball mat=m";
    for (name, req) in modes() {
        let a = render(&mut s, &req, 0.2, &format!("mat m base=0.8,0.5,0.2 rough=0.4\n{light}"));
        let b = render(&mut s, &req, 0.2, &format!("mat m base=0.8,0.5,0.2 rough=0.4 subsurface=0 subsurface_radius=0.01,0.01,0.01\n{light}"));
        assert!(a.rgba == b.rgba, "{name}");
    }
}

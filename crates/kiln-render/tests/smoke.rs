//! Smoke and fire: boxes of cells (`smoke` lines). Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it
//! alone on the card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 64;
const HEAD: &str = "kiln 1\nscene t\nrender res=64x64 view=Standard\nmesh far cube size=0.1\nobj far mesh=far pos=0,50,-20\n";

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

fn both(spp: u32) -> [(&'static str, RenderRequest); 2] {
    [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, spp) }), ("fast", RenderRequest::fast_final(N, N, 64))]
}

/// Mean linear colour of the middle 9 x 9 pixels.
fn mean(f: &Frame) -> [f64; 3] {
    let mut c = [0.0; 3];
    let r = N / 2 - 4..=N / 2 + 4;
    for (y, x) in r.clone().flat_map(|y| r.clone().map(move |x| (y, x))) {
        for (k, c) in c.iter_mut().enumerate() {
            let v = f64::from(f.rgba[((y * N + x) * 4) as usize + k]) / 255.0;
            *c += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        }
    }
    c.map(|c| c / 81.0)
}

/// Light through a ball of black smoke from a `.vdb` file against the sum along the ray. The file (written by OpenVDB)
/// holds 1 up to 0.2 m from its middle at 1, 2, 3 and then falls to 0 at 1.2 m: 1.4 m of full smoke along a ray through
/// the middle.
#[test]
fn a_vdb_file_takes_the_light_it_should() {
    let Some(mut s) = session() else { return };
    let mut bad = vec![];
    for density in [0.5f64, 1.5] {
        let t = format!(
            "{HEAD}timeline fps=24 frames=1..3\nworld color=0.6,0.6,0.6\ncam C pos=0,-6,0 rot=90,0,0 lens=100\nsmoke S file=blosc.vdb pos=-1,-2,-3 color=0 glow=0 density={density}\n"
        );
        let mut files = Assets::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../kiln-files/tests/data"));
        s.load(&kiln_lang::parse(&t).unwrap(), &mut files).unwrap();
        let want = 0.6 * (-1.4 * density).exp();
        for (mode, req) in both(512) {
            let got = mean(&s.render(&req).unwrap());
            eprintln!("density {density} {mode}: {got:.4?}, the sum says {want:.4}");
            if got.iter().any(|g| (g - want).abs() > 0.05 * want + 0.004) {
                bad.push(format!("density {density} {mode}: {got:.4?} instead of {want:.4}"));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Flames glow warm in the dark, change with the frames, light a floor, and a jump back gives the first picture again.
#[test]
fn a_fire_glows_moves_and_lights() {
    let Some(mut s) = session() else { return };
    let dir = std::env::temp_dir().join(format!("kiln-fire-{}", std::process::id()));
    let mut load = |view: &str, glow: f32, lamp: f32| {
        let t = format!(
            "{HEAD}timeline fps=24 frames=1..12\nworld color=0,0,0\nmat w base=0.8,0.8,0.8 rough=1\nmesh f plane size=6\nobj f mesh=f mat=w pos=0,0,-0.02\n{view}\nsmoke Fire fire=1 radius=0.25 detail=32 size=1,1,1.5 warm=1 glow={glow} lamp={lamp}\n"
        );
        s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(&dir)).unwrap();
        both(128).map(|(mode, req)| {
            let mut at = |f: i64| {
                s.set_frame(f).unwrap();
                s.render(&req).unwrap()
            };
            (mode, at(1), at(9), at(1))
        })
    };
    for (mode, a, b, again) in load("cam C pos=0,-4,0.25 rot=90,0,0 lens=100", 0.23, 1.0) {
        let c = mean(&a);
        eprintln!("{mode}: flames {c:.4?}, later {:.4?}", mean(&b));
        assert!(c[0] > 0.05 && c[0] > 1.5 * c[2], "{mode}: {c:?}");
        let off = |x: &Frame, y: &Frame| x.rgba.iter().zip(&y.rgba).filter(|(x, y)| x.abs_diff(**y) > 24).count();
        assert!(off(&a, &b) > 100 && off(&a, &again) < off(&a, &b) / 4, "{mode}: {} {}", off(&a, &b), off(&a, &again));
    }
    // the floor beside it, seen from above
    let floor = load("cam C pos=1.3,0,4 lens=100", 2.3, 1.0).map(|(mode, a, ..)| {
        let c = mean(&a);
        eprintln!("{mode}: floor {c:.4?}");
        assert!(c[0] > 0.004 && c[0] > 1.5 * c[2], "{mode}: {c:?}");
        c[0]
    });
    assert!((floor[0] - floor[1]).abs() < 0.2 * floor[0], "pt and fast light the floor alike: {floor:?}");
    // the lamps stand for the light of the flames: without them the floor is black, however it bounces the light
    for (mode, a, ..) in load("cam C pos=1.3,0,4 lens=100", 2.3, 0.0) {
        let c = mean(&a);
        assert!(c[0] < 2e-4, "{mode}: the floor gets light twice: {c:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Lamps stand for the glow of particles (k90) as they do for flames. A rough floor that also reflects gets no more light
/// from them than a matt one: the path tracer once counted the glow a second time in its glossy bounces (k131).
#[test]
fn the_glow_of_particles_counts_once_on_a_rough_floor() {
    let Some(mut s) = session() else { return };
    let mut floor = |mat: &str| {
        let t = format!(
            "{HEAD}timeline fps=24 frames=1..24\nworld color=0,0,0\nmat w base=0.8,0.8,0.8 {mat}\nmesh f plane size=6\nobj f mesh=f mat=w\n\
             cam C pos=1.3,0,4 lens=100\nparticles S pos=0,0,0.5 from=sphere area=0.3 burst=1:200 vel=0,0,0 gravity=0 life=9 size=0.05 glow=12 lights=3\n"
        );
        s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(std::env::temp_dir())).unwrap();
        s.set_frame(12).unwrap();
        mean(&s.render(&both(1024)[0].1).unwrap())[0]
    };
    let (matt, shiny) = (floor("rough=1 specular=0"), floor("rough=1"));
    eprintln!("floor lit by particles: matt {matt:.4}, with its reflection {shiny:.4}");
    assert!(matt > 0.05 && shiny < 1.02 * matt, "{matt} {shiny}");
}

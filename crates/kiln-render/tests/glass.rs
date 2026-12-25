//! Coloured glass (`mat base=... transmission=1`). Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it
//! alone on the graphics card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 64;
const GREEN: [f64; 3] = [0.073, 0.263, 0.107];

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

/// `shape` of `mat` straight below the camera in an even white world: only the glass can colour the light.
fn render(s: &mut Session, assets: &mut Assets, shape: &str, mat: &str, req: &RenderRequest) -> Frame {
    let t = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=1,1,1 strength=0.6\nmat g {mat} rough=0 transmission=1 ior=1.5\n\
         mesh m {shape} mat=g\nobj G mesh=m\ncam C pos=0,0,4 rot=0,0,0\n"
    );
    let scene = kiln_lang::parse(&t).unwrap();
    assert_eq!(kiln_lang::parse(&kiln_lang::print(&scene)).unwrap(), scene, "{t}");
    s.load(&scene, assets).unwrap();
    s.render(req).unwrap()
}

/// Mean linear colour, as a part of the world's light, of the columns `x` in the middle rows.
fn seen(f: &Frame, x: std::ops::Range<u32>) -> [f64; 3] {
    let mut c = [0.0; 3];
    let n = f64::from(x.len() as u32 * 8);
    for (px, py) in x.flat_map(|x| (N / 2 - 4..N / 2 + 4).map(move |y| (x, y))) {
        for (k, c) in c.iter_mut().enumerate() {
            let v = f64::from(f.rgba[((py * N + px) * 4) as usize + k]) / 255.0;
            *c += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        }
    }
    c.map(|c| c / n / 0.6)
}

fn modes() -> [(&'static str, RenderRequest); 2] {
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) };
    [("pt", pt), ("fast", RenderRequest::fast_final(N, N, 16))]
}

/// 4 % of the light is reflected without colour, the rest goes through a surface that takes `tint`.
fn through(tint: [f64; 3]) -> [f64; 3] {
    tint.map(|t| 0.04 + 0.96 * t)
}

fn near(what: &str, got: [f64; 3], want: [f64; 3]) {
    eprintln!("{what}: {got:.3?}, expected {want:.3?}");
    for k in 0..3 {
        assert!((got[k] - want[k]).abs() < 0.03, "{what}: {got:.3?}, expected {want:.3?}");
    }
}

/// Cycles and EEVEE: every surface takes the square root of the base colour, so a solid takes all of it and a single
/// sheet its square root.
#[test]
fn the_base_colour_tints_glass() {
    let Some(mut s) = session() else { return };
    let mut a = Assets::new(".");
    let green = "base=0.073,0.263,0.107";
    for (mode, req) in modes() {
        let mut see = |shape: &str, mat: &str| seen(&render(&mut s, &mut a, shape, mat, &req), N / 2 - 4..N / 2 + 4);
        near(&format!("{mode} white slab"), see("cube size=1.5", "base=1,1,1"), [1.0; 3]);
        near(&format!("{mode} green slab"), see("cube size=1.5", green), through(GREEN));
        near(&format!("{mode} green sheet"), see("plane size=1.5", green), through(GREEN.map(f64::sqrt)));
        let hand = r#"base=0.8,0.05,0.03 x={"jolteon_transmission_color":[0.3,0.5,0.4]}"#;
        near(&format!("{mode} green from a graph"), see("cube size=1.5", "{ base = vec3(0.073, 0.263, 0.107) }"), through(GREEN));
        near(&format!("{mode} no base"), see("cube size=1.5", ""), [1.0; 3]);
        near(&format!("{mode} tint by hand"), see("plane size=1.5", hand), through([0.3, 0.5, 0.4]));
    }
}

/// A texture colours the light where it is hit: a sheet of stained glass, one half green, one half clear.
#[test]
fn a_base_texture_tints_glass() {
    let Some(mut s) = session() else { return };
    let dir = std::env::temp_dir().join(format!("kiln-glass-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let px: Vec<u8> = (0..16 * 16).flat_map(|i| if i % 16 < 8 { [0, 255, 0, 255] } else { [255; 4] }).collect();
    std::fs::write(dir.join("panes.png"), kiln_render::encode_png(16, 16, &px).unwrap()).unwrap();
    let mut a = Assets::new(&dir);
    for (mode, req) in modes() {
        let f = render(&mut s, &mut a, "plane size=1.5", r#"base=1,1,1 base_tex="panes.png""#, &req);
        near(&format!("{mode} left pane"), seen(&f, N / 2 - 8..N / 2 - 4), through([0.0, 1.0, 0.0]));
        near(&format!("{mode} right pane"), seen(&f, N / 2 + 4..N / 2 + 8), [1.0; 3]);
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// A slanted pane that lies 300 m above the middle of its mesh, moved back before the camera, looks like one that is built there.
/// The card rounds in the space of the mesh, here to 0.03 mm: a ray that goes on too close behind the pane could meet it again
/// (NVIDIA does not, also with 0.008 mm).
#[test]
fn a_pane_far_from_the_middle_of_its_mesh_is_met_once() {
    let Some(mut s) = session() else { return };
    let mut a = Assets::new(".");
    for (mode, req) in modes() {
        let mut see = |pane: &str| {
            let t = format!(
                "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=1,1,1 strength=0.6\n\
                 mat g base=0.073,0.263,0.107 rough=0 transmission=1 ior=1.5\n{pane}cam C pos=0,0,4 rot=0,0,0\n"
            );
            s.load(&kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}")), &mut a).unwrap();
            seen(&s.render(&req).unwrap(), N / 2 - 4..N / 2 + 4)
        };
        let here = see("mesh m plane size=2.8 mat=g\nobj G mesh=m rot=0,45,0\n");
        // `fast` takes a mesh for a solid that is not flat along x, y or z
        let far = see(
            "code A {\n  v = [[-1.4, -1.4, 300], [1.4, -1.4, 300], [1.4, 1.4, 300], [-1.4, 1.4, 300]]\n  \
             obj(G, mesh={verts=v, faces=[[0, 1, 2, 3]]}, mat=g, pos=[-212.132034, 0, -212.132034], rot=[0, 45, 0])\n}\n",
        );
        near(&format!("{mode} pane from far away"), far, here);
        near(&format!("{mode} slanted pane"), here, through(GREEN.map(f64::sqrt)));
    }
}

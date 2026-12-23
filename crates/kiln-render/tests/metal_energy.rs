//! What rough metal and rough plastic send back in `pt` (kiln patch k103). Needs a GPU (skips without one unless
//! `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use kiln_render::{Assets, Denoise, RenderRequest, Session};

const N: u32 = 96;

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

/// Mean linear colour of a large plate under an even sky of 0.5, seen `tilt` degrees off its normal.
fn plate(s: &mut Session, mat: &str, tilt: f64) -> [f64; 3] {
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=1..2\nrender res={N}x{N} view=Standard\nworld color=1,1,1 strength=0.5\n\
         mesh plate plane size=5\nmat m {mat}\nobj Plate mesh=plate mat=m rot={tilt},0,0\ncam C pos=0,0,8 rot=0,0,0 lens=200\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
    let f = s.render(&RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 512) }).unwrap();
    let (mut c, r) = ([0.0; 3], 10);
    for y in N / 2 - r..N / 2 + r {
        for x in N / 2 - r..N / 2 + r {
            for (k, c) in c.iter_mut().enumerate() {
                let v = f64::from(f.rgba[((y * N + x) * 4) as usize + k]) / 255.0;
                *c += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            }
        }
    }
    c.map(|c| c / f64::from(4 * r * r))
}

/// A white metal keeps no light, so under an even sky it cannot be told from that sky, however rough and from any side.
/// With the approximate masking term and one bounce between the facets it was .39 at roughness .4 seen from the side and
/// .15 at roughness 1 seen from the front.
#[test]
fn white_metal_sends_back_all_light() {
    let Some(mut s) = session() else { return };
    let mut bad = Vec::new();
    for rough in [0.05, 0.2, 0.4, 0.7, 1.0] {
        let c = [0.0, 45.0, 66.42, 78.46].map(|tilt| plate(&mut s, &format!("base=1,1,1 metal=1 rough={rough}"), tilt)[1]);
        eprintln!("roughness {rough}: {c:.3?} under a sky of 0.5, view cosine 1, .71, .4, .2");
        bad.extend(c.iter().filter(|c| (**c - 0.5).abs() > 0.01).map(|c| format!("{rough}: {c:.3}")));
    }
    assert!(bad.is_empty(), "{bad:?}");
}

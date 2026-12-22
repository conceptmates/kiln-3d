//! Light through thin surfaces (`mat translucency=`). Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run
//! it through the GPU lock (`timed.sh`).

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

/// A card facing a camera above it; `rest` adds the material `card`, lights and more.
fn load(s: &mut Session, world: f32, rest: &str) {
    let t = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=1,1,1 strength={world}\n\
         mesh card plane size=1.5\nobj Card mesh=card mat=card\ncam C pos=0,0,4 rot=0,0,0\n{rest}\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
}

/// Mean linear colour of the square `x`, `y` +- `r` pixels.
fn mean(f: &Frame, x: u32, y: u32, r: u32) -> [f64; 3] {
    let mut c = [0.0; 3];
    for py in y - r..=y + r {
        for px in x - r..=x + r {
            for (k, c) in c.iter_mut().enumerate() {
                let v = f64::from(f.rgba[((py * N + px) * 4) as usize + k]) / 255.0;
                *c += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            }
        }
    }
    c.map(|c| c / f64::from((2 * r + 1).pow(2)))
}

fn modes() -> [(&'static str, RenderRequest); 2] {
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) };
    [("pt", pt), ("fast", RenderRequest::fast_final(N, N, 16))]
}

const DIFFUSE: &str = "mat card base=0.8,0.4,0.2 rough=1 specular=0";
const LEAF: &str = "mat card base=0.1,0.1,0.9 rough=1 specular=0 translucency=1 translucency_color=0.8,0.4,0.2";

#[test]
fn a_translucent_card_lit_from_behind_equals_a_diffuse_card_lit_from_the_front() {
    let Some(mut s) = session() else { return };
    for (name, world, front, back) in [
        ("sun", 0.0, "light L sun strength=2 rot=20,0,0", "light L sun strength=2 rot=160,0,0"),
        (
            "area",
            0.0,
            "light L area power=60 size=0.5,0.5 pos=0.6,0,2 rot=0,0,0",
            "light L area power=60 size=0.5,0.5 pos=0.6,0,-2 rot=180,0,0",
        ),
        ("world", 0.5, "", ""),
    ] {
        for (mode, req) in modes() {
            load(&mut s, world, &format!("{DIFFUSE}\n{front}"));
            let a = mean(&s.render(&req).unwrap(), N / 2, N / 2, 6);
            load(&mut s, world, &format!("{LEAF}\n{back}"));
            let b = mean(&s.render(&req).unwrap(), N / 2, N / 2, 6);
            eprintln!("{name} {mode}: diffuse {a:.3?}, translucent {b:.3?}");
            assert!(a[0] > 0.05, "{name} {mode}: the reference is lit ({a:?})");
            for k in 0..3 {
                assert!((b[k] / a[k] - 1.0).abs() < 0.03, "{name} {mode}: {a:?} vs {b:?}");
            }
        }
    }
}

#[test]
fn the_factor_mixes_both_sides_and_zero_is_off() {
    let Some(mut s) = session() else { return };
    let back = "light L sun strength=2 rot=180,0,0";
    for (mode, req) in modes() {
        load(&mut s, 0.0, &format!("{LEAF}\n{back}"));
        let full = mean(&s.render(&req).unwrap(), N / 2, N / 2, 6);
        load(&mut s, 0.0, &format!("{}\n{back}", LEAF.replace("translucency=1 ", "translucency=0.25 ")));
        let quarter = mean(&s.render(&req).unwrap(), N / 2, N / 2, 6);
        load(&mut s, 0.0, &format!("{DIFFUSE}\n{back}"));
        let off = mean(&s.render(&req).unwrap(), N / 2, N / 2, 6);
        eprintln!("{mode}: 1 {full:.3?}, 0.25 {quarter:.3?}, 0 {off:.4?}");
        assert!((quarter[0] / full[0] - 0.25).abs() < 0.01, "{mode}");
        assert!(off[0] < 1e-3, "{mode}: {off:?}");
    }
}

#[test]
fn translucent_cards_cast_shadows_and_are_shadowed_from_behind() {
    let Some(mut s) = session() else { return };
    let sun = "light L sun strength=2 rot=180,0,0";
    let block = "mesh block plane size=3\nmat grey base=0.5,0.5,0.5 rough=1 specular=0\n\
                 obj Block mesh=block pos=0,0,-1 mat=grey";
    for (mode, req) in modes() {
        load(&mut s, 0.0, &format!("{LEAF}\n{sun}\n{block}"));
        let dark = mean(&s.render(&req).unwrap(), N / 2, N / 2, 6);
        assert!(dark[0] < 0.01, "{mode}: something behind the card blocks its light ({dark:?})");
    }
    // Sun from above, a card over a floor seen past the card's edge from the side.
    let floor = "mesh floor plane size=6\nmat grey base=0.5,0.5,0.5 rough=1 specular=0\nobj Floor mesh=floor pos=0,0,-1 mat=grey\n\
                 light L sun strength=2 rot=0,45,0";
    let mut shade = Vec::new();
    for (mode, req) in modes() {
        for mat in [DIFFUSE, LEAF] {
            load(&mut s, 0.0, &format!("{mat}\n{floor}"));
            let f = s.render(&req).unwrap();
            // rot=0,45,0 sends the light towards -x: the shadow lies left of the card.
            let (l, r) = (mean(&f, 9, N / 2, 2), mean(&f, N - 6, N / 2, 2));
            eprintln!("{mode} {}: shadow {l:.3?}, lit {r:.3?}", &mat[9..20]);
            shade.push((mode, l[0].min(r[0]) / l[0].max(r[0])));
        }
    }
    for (mode, ratio) in shade {
        assert!(ratio < 0.45, "{mode}: shadow / lit = {ratio}");
    }
}

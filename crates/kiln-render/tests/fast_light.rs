//! Fast mode's surface light against what a closed form or the same scene drawn another way says (kiln patches m07-m13):
//! reflected energy, light shapes in glossy surfaces, clear coat, rough glass and mirrored objects. Needs a Vulkan
//! ray-query or Metal GPU; skips without one unless `KILN_REQUIRE_GPU=1`.
use kiln_render::{Assets, RenderRequest, Session};

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            None
        }
    }
}

const R: u32 = 192;
fn fast() -> RenderRequest {
    RenderRequest { spp: 32, ..RenderRequest::fast(R, R) }
}
fn pt(spp: u32) -> RenderRequest {
    RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(R, R, spp) }
}

/// `view=Standard`: pixel values are the light through the sRGB curve and nothing else.
fn shot(s: &mut Session, body: &str, req: &RenderRequest) -> Vec<u8> {
    shot_with(s, "", body, req)
}
fn shot_with(s: &mut Session, opt: &str, body: &str, req: &RenderRequest) -> Vec<u8> {
    let t = format!("kiln 1\nscene t\ntimeline fps=24 frames=0..0\nrender view=Standard{opt}\n{body}\n");
    let scene = kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}"));
    let id = s.load(&scene, &mut Assets::new(".")).expect("load");
    let f = s.render_frame(0, req).expect("render").rgba;
    s.unload(id).expect("unload");
    f
}

fn px(a: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * R + x) * 4) as usize;
    [a[i], a[i + 1], a[i + 2]]
}
/// Mean light (linear) of a square of pixels.
fn mean(a: &[u8], cx: u32, cy: u32, r: u32) -> f64 {
    let lin = |v: u8| match v as f64 / 255.0 {
        c if c <= 0.04045 => c / 12.92,
        c => ((c + 0.055) / 1.055).powf(2.4),
    };
    let all: Vec<f64> = (cy - r..=cy + r).flat_map(|y| (cx - r..=cx + r).map(move |x| (x, y))).map(|(x, y)| lin(px(a, x, y)[1])).collect();
    all.iter().sum::<f64>() / all.len() as f64
}

const CAM: &str = "cam Cam lens=50 pos=0,-4,0 rot=90,0,0";

/// White metal in an even world gives back all the light it gets, whatever its roughness: it cannot be told from the
/// background. Without the energy of the second and later bounces rough metal is up to half as bright.
#[test]
fn white_metal_vanishes_in_an_even_world() {
    let Some(mut s) = session() else { return };
    for rough in [0.05, 0.3, 0.6, 1.0] {
        let f = shot(&mut s, &format!("world color=0.5,0.5,0.5\nmat m base=1,1,1 metal=1 rough={rough}\nmesh b sphere r=0.8 seg=64 rings=32 mat=m\nobj B mesh=b\n{CAM}"), &fast());
        let (back, ball) = (mean(&f, 6, 6, 4), mean(&f, R / 2, R / 2, 30));
        assert!((ball / back - 1.0).abs() < 0.05, "rough {rough}: ball {ball:.3} background {back:.3}");
    }
}

/// An object scaled by -1 is the mirror image of the object: same lit side, same reflections.
#[test]
fn a_mirrored_object_is_lit_like_its_twin() {
    let Some(mut s) = session() else { return };
    // one object keeps its own row; six of them (single-use meshes) are baked into one static mesh
    for (req, n) in [(fast(), 1), (fast(), 6), (pt(64), 1), (pt(64), 6)] {
        let mut one = |sx: i32| {
            let balls: String = (0..n)
                .map(|i| format!("mesh b{i} sphere r=0.3 seg=64 rings=32 mat=m\nobj B{i} mesh=b{i} pos={},0,{} scale={sx},1,1\n", (i % 3) as f32 * 0.7 - 0.7, (i / 3) as f32 * 0.8 - 0.4))
                .collect();
            shot(&mut s, &format!("world color=0.2,0.2,0.2\nmat m base=0.8,0.4,0.2 rough=0.3\n{balls}light Key sun strength=3 rot=50,0,-30\n{CAM}"), &req)
        };
        let (a, b) = (one(1), one(-1));
        let d = a.iter().zip(&b).map(|(x, y)| x.abs_diff(*y) as f64).sum::<f64>() / a.len() as f64;
        assert!(d < 1.0, "{:?} x{n}: {d}", req.mode);
    }
}

/// The reflection of an area light in a glossy plate is a solid shape at 32 samples, not dots: neighbours inside it are
/// alike, and it is as bright as the path tracer's.
#[test]
fn an_area_light_reflects_as_a_solid_shape() {
    let Some(mut s) = session() else { return };
    for rough in [0.05, 0.15] {
        let body = format!(
            "world color=0,0,0\nmat m base=0.02,0.02,0.02 rough={rough}\nmesh p cube size=1 mat=m\nobj P mesh=p pos=0,0,-0.05 scale=8,8,0.1\n\
             light A area power=6 size=1.2 pos=0,3,1.2 rot=-90,0,0\ncam Cam lens=50 pos=0,-3,1.2 rot=68,0,0"
        );
        let (f, p) = (shot(&mut s, &body, &fast()), shot(&mut s, &body, &pt(256)));
        // the brightest 9 x 9 square of the path-traced picture is the middle of the reflection
        let (cx, cy) = (8..R - 8).step_by(4).flat_map(|y| (8..R - 8).step_by(4).map(move |x| (x, y))).max_by(|a, b| mean(&p, a.0, a.1, 4).total_cmp(&mean(&p, b.0, b.1, 4))).unwrap();
        let (mf, mp) = (mean(&f, cx, cy, 4), mean(&p, cx, cy, 4));
        assert!(mp > 0.02 && mp < 0.9, "rough {rough}: no reflection to test, or clipped ({mp})");
        assert!((mf / mp - 1.0).abs() < 0.2, "rough {rough}: fast {mf:.3} pt {mp:.3} at {cx},{cy}");
        let lone = (cy - 4..=cy + 4).flat_map(|y| (cx - 4..=cx + 4).map(move |x| (x, y))).filter(|&(x, y)| px(&f, x, y)[1].abs_diff(px(&f, x + 1, y)[1]) > 24).count();
        assert!(lone <= 4, "rough {rough}: {lone} of 81 neighbours differ: dots");
    }
}

/// Blender's coat lies on the base without darkening it: with a coat that reflects next to nothing (ior 1.0 .. 1.05)
/// the plate looks as without a coat, and with a real one it gets brighter, never darker, in an even world.
#[test]
fn a_clear_coat_does_not_darken_the_base() {
    let Some(mut s) = session() else { return };
    for req in [fast(), pt(64)] {
        let mut one = |coat: &str| {
            let f = shot(&mut s, &format!("world color=0.5,0.5,0.5\nmat m base=0.5,0.1,0.1 rough=0.6{coat}\nmesh b sphere r=0.8 seg=64 rings=32 mat=m\nobj B mesh=b\n{CAM}"), &req);
            mean(&f, R / 2, R / 2, 20)
        };
        let (bare, coated) = (one(""), one(" clearcoat=1 clearcoat_rough=0.03"));
        assert!(coated > bare * 1.02, "{:?}: bare {bare:.4} coated {coated:.4}", req.mode);
    }
}

/// A lamp behind a frosted pane shows as a glow in the glass.
#[test]
fn a_lamp_shines_through_frosted_glass() {
    let Some(mut s) = session() else { return };
    let body = |power: f64| {
        format!(
            "world color=0.02,0.02,0.02\nmat m base=1,1,1 transmission=1 rough=0.3 ior=1.45\nmesh p cube size=1 mat=m\nobj P mesh=p scale=2,0.1,2\n\
             light L point power={power} radius=0.1 pos=0,1.5,0\n{CAM}"
        )
    };
    let (on, off, truth) = (shot(&mut s, &body(40.0), &fast()), shot(&mut s, &body(0.0), &fast()), shot(&mut s, &body(40.0), &pt(256)));
    let c = |f: &[u8]| mean(f, R / 2, R / 2, 6);
    assert!(c(&on) > 4.0 * c(&off).max(1e-4), "glow {:.4}, without the lamp {:.4}", c(&on), c(&off));
    assert!(c(&on) / c(&truth) > 0.5 && c(&on) / c(&truth) < 2.0, "fast {:.4} pt {:.4}", c(&on), c(&truth));
}

/// How far glass bends the view follows the thickness of the object, not of its mesh or its material: a mesh scaled to a
/// pane and a pane modelled at that size are the same picture, a thick block is another one, and a block stays the same
/// when a pane of the same glass stands behind the camera.
#[test]
fn glass_takes_its_thickness_from_the_object() {
    let Some(mut s) = session() else { return };
    let mut one = |mesh: &str, scale: &str, more: &str| {
        let body = format!(
            "world color=0.5,0.5,0.5\nmat g base=1,1,1 transmission=1 rough=0 ior=1.45\nmat a base=0.9,0.1,0.1 rough=1\nmesh p {mesh} mat=g\nmesh c cube size=1 mat=a\n\
             obj P mesh=p scale={scale} rot=0,0,40\nobj C mesh=c pos=0.15,2,0 scale=0.4,0.4,3\n{more}\n{CAM}"
        );
        shot_with(&mut s, " x={\"eevee\":{\"use_raytracing\":true}}", &body, &fast())
    };
    let d = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as f64).sum::<f64>() / a.len() as f64;
    let (pane, same, block) = (one("cube size=1", "2,0.05,2", ""), one("cube size=2", "1,0.025,1", ""), one("cube size=1", "2,1.5,2", ""));
    let beside = one("cube size=1", "2,1.5,2", "obj Q mesh=p pos=0,-8,0 scale=2,0.05,2");
    assert!(d(&pane, &same) < 0.5, "same pane, two meshes: {}", d(&pane, &same));
    assert!(d(&pane, &block) > 1.0, "pane and block: {}", d(&pane, &block));
    assert!(d(&beside, &block) < 0.5, "block with a pane of the same glass elsewhere: {}", d(&beside, &block));
}

/// White furnace for the path tracer's clear coat. In an even world a black ball shows nothing but its coat, 4 % of the
/// world at the middle, however smooth the coat is; and a white ball under a coat neither makes nor loses much light.
/// Before kiln patch m16 paths never followed the coat's own lobe: at `clearcoat_rough=0.03` two thirds of it was missing.
#[test]
fn the_path_tracer_finds_the_world_in_a_smooth_coat() {
    let Some(mut s) = session() else { return };
    for rough in [0.03, 0.3] {
        let mut ball = |mat: &str| {
            let f = shot(&mut s, &format!("world color=0.5,0.5,0.5\nmat m {mat} clearcoat=1 clearcoat_rough={rough}\nmesh b sphere r=0.8 seg=96 rings=48 mat=m\nobj B mesh=b\n{CAM}"), &pt(256));
            mean(&f, R / 2, R / 2, 12) / mean(&f, 6, 6, 4)
        };
        let (black, white) = (ball("base=0,0,0 specular=0 rough=0.5"), ball("base=1,1,1 rough=0.5"));
        assert!((black / 0.04 - 1.0).abs() < 0.15, "coat {rough} on black: {black:.4} of the world, not 0.04");
        assert!((0.93..1.02).contains(&white), "coat {rough} on white: {white:.3} of the world");
    }
}

/// Glass traces its refracted rays unless the scene says no (kiln patch m17): a red wall behind a pane shows through it.
/// A scene without glass is the same picture whatever it says.
#[test]
fn glass_shows_what_stands_behind_it() {
    let Some(mut s) = session() else { return };
    let mut red = |opt: &str, glass: &str| {
        let f = shot_with(&mut s, opt, &format!("world color=0.5,0.5,0.5\nmat wall base=0.8,0.02,0.02 rough=1\nmat g {glass} rough=0.02\nmesh w cube size=1 mat=wall\nobj W mesh=w pos=0,1.5,0 scale=6,0.1,6\nmesh p sphere r=0.7 seg=64 rings=32 mat=g\nobj P mesh=p\n{CAM}"), &fast());
        (px(&f, R / 2, R / 2), f)
    };
    let (auto, off) = (red("", "transmission=1 ior=1.45").0, red(" x={\"eevee\":{\"use_raytracing\":false}}", "transmission=1 ior=1.45").0);
    assert!(auto[0] / 2 > auto[1], "the wall does not show: {auto:?}");
    assert!(off[0] / 2 < off[1], "told not to trace, but the wall shows: {off:?}");
    let (a, b) = (red("", "base=0.8,0.8,0.8").1, red(" x={\"eevee\":{\"use_raytracing\":false}}", "base=0.8,0.8,0.8").1);
    assert!(a == b, "no glass, but another picture");
}

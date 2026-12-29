//! Leaves deep in a crown get less light of the sky in fast (jolteon patch k222), also on copies in a colour of their own. Needs a GPU
//! (skips without one unless `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use kiln_ir::{MeshData, MeshSrc, PrimData, Scene};
use kiln_render::{Assets, Denoise, RenderRequest, Session};

const N: u32 = 96;
/// Squares along a panel: from 64 triangles on, equal shapes with other materials become one mesh.
const SIDE: u32 = 8;

/// A panel of one metre whose whole part of U is `mark`.
fn panel(mark: f32) -> MeshSrc {
    let mut p = PrimData::default();
    for i in 0..SIDE * SIDE {
        let (x, y) = ((i % SIDE) as f32, (i / SIDE) as f32);
        let at = |a: f32, b: f32| [(x + a) / SIDE as f32 - 0.5, (y + b) / SIDE as f32 - 0.5, 0.0];
        p.positions.extend([at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)]);
        p.uv0.extend([[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]].map(|[u, v]| [u + mark, v]));
        p.normals.extend([[0.0, 0.0, 1.0]; 4]);
        p.colors.extend([[1.0; 4]; 4]);
        p.indices.extend([0, 1, 2, 0, 2, 3].map(|k| 4 * i + k));
    }
    MeshSrc::Inline(Box::new(MeshData { prims: vec![p] }))
}

/// Three panels in a row under an even sky: all of the sky, half of it, and half of it on a copy with a material of its own.
fn scene() -> Scene {
    let t = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=0.6,0.6,0.6\nmat leaf base=0.5,0.5,0.5 rough=1\n\
         mat tinted base=0.5,0.5,0.5 rough=1\nmesh open plane size=1 mat=leaf\nmesh deep plane size=1 mat=leaf\n\
         mesh copy plane size=1 mat=tinted\nobj Open mesh=open pos=-1.2,0,0\nobj Deep mesh=deep\nobj Copy mesh=copy pos=1.2,0,0\n\
         cam C pos=0,0,5 rot=0,0,0 ortho=3.6\n"
    );
    let mut s = kiln_lang::parse(&t).unwrap();
    for m in &mut s.meshes {
        // 64 and the step, of eight
        m.src = panel(if m.name == "open" { 0.0 } else { 68.0 });
        m.extras.insert("part".into(), "tree?kind=oak".into());
    }
    s
}

#[test]
fn a_leaf_that_sees_half_the_sky_is_darker_in_every_colour() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    s.load(&scene(), &mut Assets::new(".")).unwrap();
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) };
    // fast again after pt: the session switches the marks off and on
    let fast = RenderRequest::fast_final(N, N, 8);
    for (mode, req) in [("fast", &fast), ("pt", &pt), ("fast", &fast)] {
        let f = s.render(req).unwrap();
        let light = [16, 48, 80].map(|x: u32| {
            let px = (x - 6..x + 6).flat_map(|x| (N / 2 - 6..N / 2 + 6).map(move |y| (x, y)));
            let one = |(x, y)| (f64::from(f.rgba[((y * N + x) * 4) as usize]) / 255.0).powf(2.2);
            px.map(one).sum::<f64>() / 144.0
        });
        let (deep, copy) = (light[1] / light[0], light[2] / light[0]);
        eprintln!("{mode}: open {:.3}, deep {deep:.3} of it, copy {copy:.3}", light[0]);
        assert!(light[0] > 0.1, "{mode}: no light");
        assert!((copy / deep - 1.0).abs() < 0.03, "{mode}: deep {deep:.3}, copy {copy:.3}");
        // half the sky, and what neighbours of the same grey hand on (Jimenez et al. 2016): 0.68 of the light at a base of 0.5
        let want = if mode == "pt" { 0.95..1.05 } else { 0.65..0.71 };
        assert!(want.contains(&deep), "{mode}: a deep leaf has {deep:.3} of the light");
    }
}

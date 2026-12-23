//! Skinned meshes far from their rest pose (jolteon patch k126). Needs a GPU (skips without one unless
//! `KILN_REQUIRE_GPU=1`); run it alone on the card.

use kiln_render::{Assets, Denoise, RenderRequest, Session};
use std::time::Instant;

const N: u32 = 256;

/// Two balls on the same spot, `n` x `n` corners each, each with a bone of its own, as a `.glb`.
fn balls(n: u32) -> Vec<u8> {
    use serde_json::json;
    let (mut bin, mut views, count) = (Vec::<u8>::new(), vec![], 2 * n * n);
    let mut add = |bytes: Vec<u8>| {
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        bin.extend(bytes);
    };
    let at = |i: u32| {
        let (r, s) = (i / n % n, i % n);
        let (a, b) = (std::f32::consts::PI * r as f32 / (n - 1) as f32, std::f32::consts::TAU * s as f32 / (n - 1) as f32);
        [a.sin() * b.cos(), a.cos(), -a.sin() * b.sin()]
    };
    let le = |scale: f32| (0..count).flat_map(at).flat_map(|x| (x * scale).to_le_bytes()).collect::<Vec<u8>>();
    add(le(0.5));
    add(le(1.0));
    add((0..count).flat_map(|i| [(i / (n * n)) as u8, 0, 0, 0]).collect());
    add((0..count).flat_map(|_| [1.0f32, 0.0, 0.0, 0.0]).flat_map(f32::to_le_bytes).collect());
    let quads = (0..2).flat_map(|b| (0..n - 1).flat_map(move |r| (0..n - 1).map(move |s| b * n * n + r * n + s)));
    add(quads.flat_map(|i| [i, i + n, i + n + 1, i, i + n + 1, i + 1]).flat_map(u32::to_le_bytes).collect());
    let part = |v: u32, c: u32, n: u32, t: &str| json!({"bufferView": v, "componentType": c, "count": n, "type": t});
    let mut pos = part(0, 5126, count, "VEC3");
    (pos["min"], pos["max"]) = (json!([-0.5, -0.5, -0.5]), json!([0.5, 0.5, 0.5]));
    let mut j = serde_json::to_vec(&json!({
        "asset": {"version": "2.0"}, "buffers": [{"byteLength": bin.len()}], "bufferViews": views,
        "accessors": [pos, part(1, 5126, count, "VEC3"), part(2, 5121, count, "VEC4"), part(3, 5126, count, "VEC4"),
            part(4, 5125, 12 * (n - 1) * (n - 1), "SCALAR")],
        "meshes": [{"name": "Balls", "primitives": [{"indices": 4,
            "attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3}}]}],
        "nodes": [{"mesh": 0, "name": "Balls"}], "scenes": [{"nodes": [0]}], "scene": 0
    }))
    .unwrap();
    j.resize(j.len().next_multiple_of(4), b' ');
    let mut out = b"glTF".to_vec();
    [2, (28 + j.len() + bin.len()) as u32, j.len() as u32].iter().for_each(|v| out.extend(v.to_le_bytes()));
    out.extend(b"JSON".iter().chain(&j).copied().chain((bin.len() as u32).to_le_bytes()));
    out.extend(b"BIN\0".iter().chain(&bin));
    out
}

/// Both balls lie on each other in the rest pose and stand apart in the picture. With only a refit a ray near one of them
/// searches both; the renderer sees that and builds the tree anew, once, and the picture stays the same.
#[test]
fn parts_that_come_apart_get_a_new_search_tree() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("balls.glb"), balls(400)).unwrap();
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..10\nrender res={N}x{N} view=Standard\nworld color=0.5,0.6,0.7\n\
         mat m base=0.6,0.5,0.4 rough=0.6\nmesh floor plane size=12 mat=m\nobj Floor mesh=floor pos=0,0,-0.5\n\
         mesh balls from \"balls.glb#Balls\"\nobj Rig\nobj A parent=Rig\nobj B parent=Rig\nskin Rig root=Rig joints=A,B\n\
         obj Balls mesh=balls mat=m skin=Rig parent=Rig\nlight Sun sun strength=2 rot=40,0,30\n\
         cam C pos=0,-6,1.5 rot=80,0,0 lens=50\nclip m\ntrack m A.pos linear 0:-0.8,0,0 10:-1,0,0\ntrack m B.pos linear 0:0.8,0,0 10:1,0,0\n"
    );
    let scene = kiln_lang::parse(&t).unwrap();
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 64) }), ("fast", RenderRequest::fast_final(N, N, 64))] {
        let mut look = |only_refit: bool| {
            // read when a scene is loaded; this is the only test in this program
            if only_refit { std::env::set_var("KILN_BLAS_REBUILD", "0") } else { std::env::remove_var("KILN_BLAS_REBUILD") }
            s.load(&scene, &mut Assets::new(dir)).unwrap();
            s.render(&req).unwrap(); // kernels and buffers
            let t = Instant::now();
            let frames: Vec<Vec<u8>> = [0, 5, 10].map(|f| {
                s.set_frame(f).unwrap();
                s.render(&req).unwrap().rgba
            }).into();
            (frames, t.elapsed().as_secs_f64() * 1e3 / 3.0, s.trees_built())
        };
        let ((old, slow, none), (new, quick, built)) = (look(true), look(false));
        let off = old.iter().flatten().zip(new.iter().flatten()).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / (old.len() * old[0].len()) as f64;
        let seen = old[0].iter().zip(&old[2]).filter(|(a, b)| a.abs_diff(**b) > 20).count();
        eprintln!("{mode}: {slow:.1} ms a frame with refits only, {quick:.1} ms with {built} new tree; {off:.4} of 255 off");
        assert_eq!((none, built), (0, 1), "{mode}");
        assert!(seen > 1000, "{mode}: the balls do not move");
        assert!(off < 0.1, "{mode}: {off}");
    }
}

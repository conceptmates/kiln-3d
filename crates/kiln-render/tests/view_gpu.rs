//! View transforms on the GPU against the CPU's (`jolteon_cpu::postfx::apply_tonemap`), on glowing patches whose scene
//! colour is known. Needs a GPU (`KILN_REQUIRE_GPU=1` makes a missing one an error); run it through the GPU lock.
use jolteon_ir::{ToneMapper, Vec3};
use kiln_ir::{Camera, Id, Material, Mesh, MeshData, MeshInst, MeshSrc, ObjKind, Object, PrimData, Scene};
use kiln_render::{ErrorKind, RenderRequest, Session};

const W: usize = 320;
const H: usize = 160;
/// Dark, mid and bright, grey and strong colours.
const COLORS: [[f32; 3]; 8] = [
    [0.02, 0.02, 0.02],
    [0.18, 0.18, 0.18],
    [1.0, 1.0, 1.0],
    [0.8, 0.05, 0.02],
    [0.05, 0.6, 0.1],
    [0.03, 0.08, 0.9],
    [4.0, 1.5, 0.3],
    [0.5, 0.35, 0.05],
];

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(e) => {
            assert_eq!(e.kind, ErrorKind::NoGpu);
            kiln_skip::skip("no GPU");
            None
        }
    }
}

/// Four by two patches, 1 m apart, seen from above.
fn patches(view: &str) -> Scene {
    let mut s = Scene::new("patches");
    s.render.view = view.into();
    (s.world.color, s.world.strength) = ([0.0; 3], 0.0);
    let mut p = PrimData::default();
    for (x, y) in [(-0.4f32, -0.4f32), (0.4, -0.4), (0.4, 0.4), (-0.4, 0.4)] {
        p.positions.push([x, y, 0.0]);
        p.normals.push([0.0, 0.0, 1.0]);
        p.uv0.push([0.0, 0.0]);
    }
    p.indices.extend([0, 1, 2, 0, 2, 3]);
    for (i, c) in COLORS.iter().enumerate() {
        let id = s.alloc_id();
        let mut m = Material::new(id, &format!("m{i}"));
        m.base = [0.0, 0.0, 0.0, 1.0];
        (m.emit, m.emit_strength) = (*c, 1.0);
        s.materials.push(m);
        let mesh = s.alloc_id();
        let src = MeshSrc::Inline(Box::new(MeshData { prims: vec![p.clone()] }));
        s.meshes.push(Mesh { id: mesh, name: format!("q{i}"), src, mats: vec![id], targets: vec![], extras: Default::default() });
        let mut o = Object::new(Id(0), &format!("p{i}"));
        o.kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None });
        o.xf.pos = [(i % 4) as f32 - 1.5, 0.5 - (i / 4) as f32, 0.0];
        s.add_object(o);
    }
    let mut cam = Object::new(Id(0), "Cam");
    cam.kind = ObjKind::Camera(Camera { lens: 36.0, sensor: 36.0, ..Default::default() });
    cam.xf.pos = [0.0, 0.0, 4.0];
    s.add_object(cam);
    s
}

/// The mean of the middle of every patch, 0 to 255.
fn shades(s: &mut Session, sc: &Scene, pt: bool) -> Vec<[f32; 3]> {
    let id = s.load(sc, &mut kiln_render::Assets::new(env!("CARGO_TARGET_TMPDIR"))).unwrap();
    s.activate(id).unwrap();
    let (w, h) = (W as u32, H as u32);
    let f = s.render(&if pt { RenderRequest::pt(w, h, 8) } else { RenderRequest::fast(w, h) }).unwrap();
    (0..COLORS.len())
        .map(|i| {
            let at = [40 + 80 * (i % 4), 40 + 80 * (i / 4)];
            let mut sum = [0.0; 3];
            for (y, x) in (at[1] - 8..at[1] + 8).flat_map(|y| (at[0] - 8..at[0] + 8).map(move |x| (y, x))) {
                (0..3).for_each(|k| sum[k] += f32::from(f.rgba[(y * W + x) * 4 + k]) / 256.0);
            }
            sum
        })
        .collect()
}

fn srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn cpu(c: [f32; 3], tm: ToneMapper) -> [f32; 3] {
    let v = jolteon_cpu::postfx::apply_tonemap(Vec3::new(c[0], c[1], c[2]), tm);
    [v.x, v.y, v.z].map(srgb)
}

/// Patches where `got` is not `want` (0 to 1).
fn off(what: &str, got: &[[f32; 3]], want: impl Fn([f32; 3]) -> [f32; 3]) -> Vec<String> {
    let pairs = COLORS.iter().zip(got);
    pairs
        .filter_map(|(c, g)| {
            let w = want(*c).map(|v| v * 255.0);
            ((0..3).any(|k| (g[k] - w[k]).abs() > 2.0)).then(|| format!("{what}: {c:?} is {g:.0?}, not {w:.0?}"))
        })
        .collect()
}

#[test]
fn every_view_is_the_same_on_both() {
    let Some(mut s) = session() else { return };
    let mut bad = vec![];
    for (view, tm) in [
        ("Standard", ToneMapper::Standard),
        ("AgX", ToneMapper::Agx),
        ("Filmic", ToneMapper::Filmic),
        ("aces", ToneMapper::AcesFitted),
        ("ACES 1.3", ToneMapper::AcesFitted),
        ("Khronos PBR Neutral", ToneMapper::PbrNeutral),
    ] {
        for pt in [false, true] {
            let got = shades(&mut s, &patches(view), pt);
            bad.extend(off(&format!("{view} {}", if pt { "pt" } else { "fast" }), &got, |c| cpu(c, tm)));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// `render lut=`: the file's table on the finished colours, as much of it as `lut_mix` says.
#[test]
fn a_lut_file_is_the_same_on_both() {
    let Some(mut s) = session() else { return };
    let n = 5;
    let mut t = format!("TITLE \"warm\"\nLUT_3D_SIZE {n}\n");
    let mut rgb = vec![];
    for i in 0..n * n * n {
        let [r, g, b] = [i % n, i / n % n, i / n / n].map(|v| v as f32 / (n - 1) as f32);
        rgb.push([r.powf(0.8), g * 0.9 + 0.1 * r * b, (b * 0.7 + 0.1).min(1.0 - 0.3 * r)]);
        t += &rgb[i].map(|v| v.to_string()).join(" ");
        t += "\n";
    }
    std::fs::write(std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("warm.cube"), t).unwrap();
    let lut = jolteon_ir::KilnLut { size: n, rgb };
    let mut bad = vec![];
    for (mix, pt) in [(1.0, false), (1.0, true), (0.4, false), (0.4, true)] {
        let mut sc = patches("Standard");
        (sc.render.lut, sc.render.lut_mix) = (Some("warm.cube".into()), mix);
        let got = shades(&mut s, &sc, pt);
        bad.extend(off(&format!("mix {mix} pt {pt}"), &got, |c| {
            let c = cpu(c, ToneMapper::Standard).map(|v| v.clamp(0.0, 1.0));
            let l = lut.at(c);
            std::array::from_fn(|k| c[k] + (l[k] - c[k]) * mix)
        }));
    }
    // and a scene without one after it
    bad.extend(off("no lut", &shades(&mut s, &patches("Standard"), false), |c| cpu(c, ToneMapper::Standard).map(|v| v.min(1.0))));
    assert!(bad.is_empty(), "{}", bad.join("\n"));

    let mut sc = patches("AgX");
    sc.render.lut = Some("none_such.cube".into());
    let e = s.load(&sc, &mut kiln_render::Assets::new(env!("CARGO_TARGET_TMPDIR"))).unwrap_err().to_string();
    assert!(e.contains("lut=\"none_such.cube\""), "{e}");
    let e = s.load(&patches("ACES 2.0"), &mut kiln_render::Assets::new(".")).unwrap_err().to_string();
    assert!(e.contains("mode=blender only") && e.contains("ACES 1.3"), "{e}");
}

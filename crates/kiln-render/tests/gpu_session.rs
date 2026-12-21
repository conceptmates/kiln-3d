//! GPU integration test of the resident session. Needs a Vulkan ray-query GPU and the Phase 0 generic scenes
//! (`KILN_TEST_SCENES`: holds `character_anim/`, `product_pbr/`, ...). Skips when either is missing,
//! unless `KILN_REQUIRE_GPU=1`. Run it through the GPU lock (`timed.sh`).

use kiln_render::{
    extras::ExtrasOptions, Cut, ErrorKind, FrameDeltas, GltfOptions, GltfScene, Mode, Mp4Writer,
    RenderRequest, SceneSnapshot, SceneSource, Session, ShotId, StaticSource, VideoOptions,
};
use std::path::PathBuf;

fn scenes_dir() -> PathBuf {
    std::env::var_os("KILN_TEST_SCENES")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn tmp_dir() -> PathBuf {
    let d = std::env::var_os("KILN_TEST_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")))
        .join("kiln-render-gpu-test");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn session_or_skip() -> Option<Session> {
    let required = std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1");
    let have_scenes = scenes_dir().join("character_anim/scene.glb").is_file();
    match Session::new() {
        Ok(s) if have_scenes => Some(s),
        Ok(_) if required => panic!(
            "KILN_REQUIRE_GPU=1 but test scenes are missing under {}",
            scenes_dir().display()
        ),
        Ok(_) => None,
        Err(e) if required => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(e) => {
            assert_eq!(e.kind, ErrorKind::NoGpu);
            None
        }
    }
}

fn opts() -> GltfOptions {
    GltfOptions {
        extras: ExtrasOptions::default(),
        aspect: Some(16.0 / 9.0),
        ..GltfOptions::default()
    }
}

#[test]
fn resident_session_end_to_end() {
    let Some(mut s) = session_or_skip() else {
        eprintln!("skipped: no GPU or no test scenes (set KILN_TEST_SCENES)");
        return;
    };
    assert!(!s.device_name().is_empty());
    assert!(!kiln_render::is_software_device(s.device_name()));
    let shot = s
        .load_source(Box::new(
            GltfScene::load(&scenes_dir().join("character_anim"), &opts()).unwrap(),
        ))
        .unwrap();
    assert_eq!(s.active(), Some(shot));
    let info = s.shot_info(shot).unwrap().clone();
    assert!(
        info.deform_vertices > 0 && info.dynamic_objects > 0,
        "{info:?}"
    );
    assert_eq!(s.timeline().unwrap(), info.timeline);
    assert!(s.shot_info(ShotId(9)).is_err());

    let req = RenderRequest::fast(320, 180);
    assert!(s.warm(&req).unwrap() >= 0.0);
    // Animation changes the image; the resident scene is not re-uploaded (allocation stays flat).
    let f0 = s.render_frame(0, &req).unwrap();
    let alloc_after_first = s.memory().allocated_bytes;
    assert_eq!(f0.label.mode, Mode::Fast);
    assert_eq!(f0.label.engine, kiln_render::ENGINE);
    assert_eq!(f0.label, s.label(&req));
    assert_eq!(f0.rgba.len(), 320 * 180 * 4);
    s.set_time(0.5).unwrap();
    let f15 = s.render(&req).unwrap();
    assert_ne!(f0.rgba, f15.rgba, "animation did not change the frame");
    let up = s.set_frame(30).unwrap();
    assert!(up >= 0.0);
    let f30 = s.render(&req).unwrap();
    assert!(f30.timing.update_ms > 0.0 && f30.timing.render_ms > 0.0);
    assert_eq!(
        s.memory().allocated_bytes,
        alloc_after_first,
        "per-frame allocations"
    );
    s.reset_memory_peak();
    assert!(s.memory().peak_bytes >= s.memory().allocated_bytes);
    // Same frame twice is deterministic once history is reset.
    s.set_frame(30).unwrap();
    s.reset_history();
    let again = s.render(&req).unwrap();
    s.set_frame(30).unwrap();
    s.reset_history();
    assert_eq!(again.rgba, s.render(&req).unwrap().rgba);
    // An empty delta set is accepted.
    s.apply_deltas(&FrameDeltas::default()).unwrap();

    // Path tracing and the opt-in audit path over the same resident scene.
    let pt = s.render(&RenderRequest::pt(160, 90, 4)).unwrap();
    assert_eq!((pt.label.mode, pt.label.spp), (Mode::Pt, 4));
    let audited = s.render(&RenderRequest { audit: true, ..req }).unwrap();
    assert!(audited.audit.as_deref().is_some_and(|a| !a.is_empty()));
    assert!(s.render(&RenderRequest::fast(0, 10)).is_err());

    // A second shot, a cut sequence to MP4 and PNG output.
    let still = s
        .load_source(Box::new(StaticSource::new(SceneSnapshot::from_scene(
            "still",
            GltfScene::load(&scenes_dir().join("toon_npr"), &opts())
                .unwrap()
                .snapshot()
                .scene
                .clone(),
        ))))
        .unwrap();
    s.activate(still).unwrap();
    assert_eq!(s.active(), Some(still));
    let dir = tmp_dir();
    let mp4 = dir.join("seq.mp4");
    let cuts = [
        Cut {
            shot,
            start: 0,
            frames: 4,
        },
        Cut {
            shot: still,
            start: 0,
            frames: 3,
        },
    ];
    match s.render_sequence(&cuts, &req, &mp4, &VideoOptions::default()) {
        Ok(rep) => {
            assert_eq!(rep.timings.len(), 7);
            assert_eq!(rep.cut_frames, vec![0, 4]);
            assert_eq!(rep.video.frames, 7);
            assert!(rep.video.bytes > 0 && mp4.is_file());
        }
        Err(e) if e.kind == ErrorKind::Encode => {
            eprintln!("ffmpeg/NVENC unavailable, sequence encode skipped: {e}")
        }
        Err(e) => panic!("{e}"),
    }
    assert!(s
        .render_sequence(&[], &req, &mp4, &VideoOptions::default())
        .is_err());
    let png = dir.join("f30.png");
    f30.save_png(&png).unwrap();
    assert!(std::fs::metadata(&png).unwrap().len() > 100);
    // Mp4Writer rejects wrong frame sizes.
    if let Ok(mut w) = Mp4Writer::start(&dir.join("bad.mp4"), 16, 16, &VideoOptions::default()) {
        assert!(w.push(vec![0; 10]).is_err());
        w.push(vec![0; 16 * 16 * 4]).unwrap();
        let _ = w.finish();
    }
}

/// A small kiln-ir scene: a cube with a material, a point light and a camera.
fn ir_scene() -> kiln_ir::Scene {
    use kiln_ir::{
        Camera, Id, Light, LightKind, Material, Mesh, MeshInst, MeshSrc, ObjKind, Object, Prim,
    };
    let mut s = kiln_ir::Scene::new("ir_test");
    let (mat, mesh) = (s.alloc_id(), s.alloc_id());
    let mut red = Material::new(mat, "red");
    red.base = [0.8, 0.05, 0.05, 1.0];
    s.materials.push(red);
    s.meshes.push(Mesh {
        id: mesh,
        name: "box".into(),
        src: MeshSrc::Prim(Prim::Cube { size: 1.0 }),
        mats: vec![mat],
        targets: vec![],
        extras: Default::default(),
    });
    let mut cube = Object::new(Id(0), "Cube");
    cube.kind = ObjKind::Mesh(MeshInst {
        mesh,
        skin: None,
        morph: vec![],
        outline: None,
    });
    s.add_object(cube);
    let mut key = Object::new(Id(0), "Key");
    let mut l = Light::new(LightKind::Point);
    l.power = 2000.0;
    key.kind = ObjKind::Light(l);
    key.xf.pos = [3.0, -3.0, 4.0];
    s.add_object(key);
    let mut cam = Object::new(Id(0), "Cam");
    cam.kind = ObjKind::Camera(Camera::default());
    cam.xf.pos = [0.0, -6.0, 2.0];
    cam.xf.rot = [1.25, 0.0, 0.0];
    s.add_object(cam);
    s
}

#[test]
fn kiln_ir_scene_edits() {
    let Some(mut s) = session_or_skip() else {
        eprintln!("skipped: no GPU or no test scenes (set KILN_TEST_SCENES)");
        return;
    };
    let mut scene = ir_scene();
    let mut assets = kiln_render::Assets::new(tmp_dir());
    let shot = s.load(&scene, &mut assets).unwrap();
    let req = RenderRequest::fast(320, 180);
    let a = s.render_frame(0, &req).unwrap();
    let cube = scene.find(kiln_ir::Kind::Object, "Cube").unwrap();

    // Move: applied in place, the image changes, nothing is re-uploaded.
    let mut tx = scene.begin();
    let mut xf = tx.object(cube).unwrap().xf;
    xf.pos[2] += 0.6;
    tx.set_xf(cube, xf).unwrap();
    let cs = tx.commit().unwrap();
    let alloc = s.memory().allocated_bytes;
    let r = s.apply(&scene, &cs, &mut assets).unwrap();
    assert_eq!((r.reloaded, r.incremental), (false, 1), "{r:?}");
    assert_eq!(s.memory().allocated_bytes, alloc);
    let b = s.render(&req).unwrap();
    assert_ne!(a.rgba, b.rgba, "move did not change the image");
    // It survives playback (the edit is part of the shot now).
    let b2 = s.render_frame(0, &req).unwrap();
    assert_eq!(b.rgba.len(), b2.rgba.len());

    // Material base colour: in place.
    let red = scene.find(kiln_ir::Kind::Material, "red").unwrap();
    let mut tx = scene.begin();
    tx.material(red).unwrap().base = [0.05, 0.05, 0.8, 1.0];
    let cs = tx.commit().unwrap();
    let r = s.apply(&scene, &cs, &mut assets).unwrap();
    assert!(!r.reloaded, "{r:?}");
    let c = s.render(&req).unwrap();
    assert_ne!(b.rgba, c.rgba, "material edit did not change the image");

    // Light power: re-upload of the same shot.
    let key = scene.find(kiln_ir::Kind::Object, "Key").unwrap();
    let mut tx = scene.begin();
    if let kiln_ir::ObjKind::Light(l) = &mut tx.object(key).unwrap().kind {
        l.power = 200.0;
    }
    let cs = tx.commit().unwrap();
    let r = s.apply(&scene, &cs, &mut assets).unwrap();
    assert!(r.reloaded && r.reason.is_some(), "{r:?}");
    assert_eq!(s.active(), Some(shot));
    let d = s.render(&req).unwrap();
    assert_ne!(c.rgba, d.rgba, "light edit did not change the image");

    // A glTF-loaded shot refuses kiln-ir edits with a clear error.
    let g = s
        .load_source(Box::new(
            GltfScene::load(&scenes_dir().join("toon_npr"), &opts()).unwrap(),
        ))
        .unwrap();
    s.activate(g).unwrap();
    let cs = scene.begin().commit().unwrap();
    assert_eq!(
        s.apply(&scene, &cs, &mut assets).unwrap_err().kind,
        ErrorKind::InvalidInput
    );
}

#[test]
fn camera_override_and_pt_seed() {
    let Some(mut s) = session_or_skip() else {
        eprintln!("skipped: no GPU or no test scenes (set KILN_TEST_SCENES)");
        return;
    };
    s.load_source(Box::new(
        GltfScene::load(&scenes_dir().join("product_pbr"), &opts()).unwrap(),
    ))
    .unwrap();
    let req = RenderRequest::fast(320, 180);
    s.set_frame(0).unwrap();
    let cam = *s.scene_camera().unwrap();
    s.reset_history();
    let a = s.render(&req).unwrap();
    // A moved override camera changes the image and leaves the scene camera alone.
    let mut moved = cam;
    moved.pos.x += 0.5;
    moved.target.x += 0.5;
    s.set_camera_override(Some(moved));
    s.reset_history();
    let b = s.render(&req).unwrap();
    assert_ne!(a.rgba, b.rgba);
    assert_eq!(s.scene_camera().unwrap().pos.x, cam.pos.x);
    s.set_camera_override(None);
    s.reset_history();
    assert_eq!(s.render(&req).unwrap().rgba, a.rgba);
    // Path tracing: the seed changes the noise and is deterministic.
    let pt = RenderRequest::pt(160, 90, 2);
    s.set_pt_seed(7);
    let p7 = s.render(&pt).unwrap();
    s.set_pt_seed(8);
    assert_ne!(s.render(&pt).unwrap().rgba, p7.rgba);
    s.set_pt_seed(7);
    assert_eq!(s.render(&pt).unwrap().rgba, p7.rgba);
    // jolteon k57: the path tracer keeps its buffers between calls; the first p7 had fresh ones, the one above reused
    // them, and a call at another size in between replaces them.
    assert_eq!(s.render(&RenderRequest::pt(96, 54, 2)).unwrap().rgba.len(), 96 * 54 * 4);
    assert_eq!(s.render(&pt).unwrap().rgba, p7.rgba);
}

/// kiln patch k33 regression: sessions created, used and dropped on several threads at once, each thread
/// exiting right after its drop. NVIDIA's driver deadlocked when `vkDestroyDevice` on one thread overlapped the
/// exit cleanup of another thread that had used Vulkan, so the Vulkan device is now process-wide (NOTES k33).
/// Before the fix this hung within a few runs; run it under a timeout.
/// Two fresh sessions render the same fast frame bit for bit. On Metal, motion_graphics frame 59 (blended, textured
/// emissive cards) came out with random 8x4 blocks that differed from run to run (jolteon k51).
#[test]
fn fast_frames_are_deterministic() {
    let render = || -> Option<Vec<u8>> {
        let mut s = session_or_skip()?;
        let src = GltfScene::load(&scenes_dir().join("motion_graphics"), &opts()).unwrap();
        s.load_source(Box::new(src)).unwrap();
        s.set_frame(59).unwrap();
        Some(s.render(&RenderRequest::fast(960, 540)).unwrap().rgba)
    };
    let Some(a) = render() else {
        eprintln!("skipped: no GPU or no test scenes");
        return;
    };
    let b = render().unwrap();
    let differ = a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p != q).count();
    assert_eq!(differ, 0, "{differ} pixels differ between two renders of the same frame");
}

/// A floor, a wall slab (x in -1.2..-1.0) and a 1 m square area light pointing down with its centre at `light_x`.
fn wall_light_scene(light_x: f32) -> kiln_ir::Scene {
    use kiln_ir::{Camera, Id, Light, LightKind, Material, Mesh, MeshInst, MeshSrc, ObjKind, Object, Prim};
    let mut s = kiln_ir::Scene::new("wall_light");
    let mat = s.alloc_id();
    let mut grey = Material::new(mat, "grey");
    grey.base = [0.6, 0.6, 0.6, 1.0];
    s.materials.push(grey);
    for (name, prim, pos, scale) in [
        ("floor", Prim::Plane { size: 10.0 }, [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
        ("wall", Prim::Cube { size: 1.0 }, [-1.1, 0.0, 1.5], [0.2, 4.0, 3.0]),
    ] {
        let mesh = s.alloc_id();
        s.meshes.push(Mesh { id: mesh, name: name.into(), src: MeshSrc::Prim(prim), mats: vec![mat], targets: vec![], extras: Default::default() });
        let mut o = Object::new(Id(0), name);
        o.kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None });
        o.xf.pos = pos;
        o.xf.scale = scale;
        s.add_object(o);
    }
    let mut key = Object::new(Id(0), "Key");
    let mut l = Light::new(LightKind::Area);
    l.power = 300.0;
    l.size = [1.0, 1.0];
    key.kind = ObjKind::Light(l);
    key.xf.pos = [light_x, 0.0, 2.0];
    s.add_object(key);
    let mut cam = Object::new(Id(0), "Cam");
    cam.kind = ObjKind::Camera(Camera::default());
    cam.xf.pos = [1.0, -4.0, 3.0];
    cam.xf.rot = [0.98, 0.0, 0.0];
    s.add_object(cam);
    s
}

/// jolteon k52: in fast mode a light whose centre lies on a wall's face lights the room with its whole shape, as
/// EEVEE's light-centre shadow maps do; 2 cm behind the face the wall blocks the half inside it, as usual (whole-frame
/// display luma +9.6% on Metal).
#[test]
fn fast_light_centre_on_a_wall() {
    let mean = |light_x: f32| -> Option<f64> {
        let mut s = session_or_skip()?;
        let mut assets = kiln_render::Assets::new(tmp_dir());
        s.load(&wall_light_scene(light_x), &mut assets).unwrap();
        let f = s.render(&RenderRequest::fast_final(320, 180, 8)).unwrap();
        let sum: f64 = f.rgba.chunks(4).map(|p| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64).sum();
        Some(sum / (f.rgba.len() / 4) as f64)
    };
    let Some(on) = mean(-1.0) else {
        eprintln!("skipped: no GPU or no test scenes");
        return;
    };
    let behind = mean(-1.02).unwrap();
    assert!(on > behind * 1.05, "light centre on the wall face {on:.1}, 2 cm behind it {behind:.1}");
}

/// A grey floor under a sun with a dark slab between them; `cam_z` 1 looks down from under the slab, 3 from above it.
fn slab_scene(shadow: bool, camera: bool, cam_z: f32) -> kiln_ir::Scene {
    use kiln_ir::{Camera, Id, Light, LightKind, Material, Mesh, MeshInst, MeshSrc, ObjKind, Object, Prim};
    let mut s = kiln_ir::Scene::new("slab");
    for (name, prim, pos, scale, grey) in [
        ("floor", Prim::Plane { size: 10.0 }, [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], 0.6),
        ("slab", Prim::Cube { size: 1.0 }, [0.0, 0.0, 2.0], [6.0, 6.0, 0.05], 0.15),
    ] {
        let mat = s.alloc_id();
        let mut m = Material::new(mat, name);
        m.base = [grey, grey, grey, 1.0];
        s.materials.push(m);
        let mesh = s.alloc_id();
        s.meshes.push(Mesh { id: mesh, name: name.into(), src: MeshSrc::Prim(prim), mats: vec![mat], targets: vec![], extras: Default::default() });
        let mut o = Object::new(Id(0), name);
        o.kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None });
        o.xf.pos = pos;
        o.xf.scale = scale;
        if name == "slab" {
            o.shadow = shadow;
            o.camera = camera;
        }
        s.add_object(o);
    }
    let mut sun = Object::new(Id(0), "Sun");
    let mut l = Light::new(LightKind::Sun);
    l.power *= 3.0; // lux: Blender strength 3
    sun.kind = ObjKind::Light(l);
    sun.xf.pos = [0.0, 0.0, 5.0];
    s.add_object(sun);
    let mut cam = Object::new(Id(0), "Cam");
    cam.kind = ObjKind::Camera(Camera::default());
    cam.xf.pos = [0.0, 0.0, cam_z];
    s.add_object(cam);
    s
}

/// kiln k55: `obj shadow=false` / `camera=false` reach K-native in both modes (they were dropped, so a shadow=false
/// backdrop still shadowed the sun: k8prod_r1 fast vs EEVEE 0.942 -> 0.955), and a camera-hidden object keeps its
/// shadow in fast mode too (jolteon k55; the fast blocker rays skipped it).
#[test]
fn object_shadow_and_camera_visibility() {
    let Some(mut s) = session_or_skip() else {
        eprintln!("skipped: no GPU or no test scenes");
        return;
    };
    let mut mean = |shadow: bool, camera: bool, cam_z: f32, pt: bool| -> f64 {
        let mut assets = kiln_render::Assets::new(tmp_dir());
        let id = s.load(&slab_scene(shadow, camera, cam_z), &mut assets).unwrap();
        s.activate(id).unwrap();
        let req = if pt { RenderRequest::pt(160, 90, 4) } else { RenderRequest::fast_final(160, 90, 4) };
        let f = s.render(&req).unwrap();
        let sum: f64 = f.rgba.chunks(4).map(|p| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64).sum();
        sum / (f.rgba.len() / 4) as f64
    };
    for pt in [false, true] {
        let shaded = mean(true, true, 1.0, pt);
        let lit = mean(false, true, 1.0, pt);
        let slab = mean(true, true, 3.0, pt);
        let hidden = mean(true, false, 3.0, pt);
        let ghost = mean(false, false, 3.0, pt);
        eprintln!(
            "pt={pt}: floor under the slab {shaded:.1}, slab shadow=false {lit:.1}; from above: slab {slab:.1}, \
             camera=false {hidden:.1}, camera=false shadow=false {ghost:.1}"
        );
        assert!(lit > shaded + 40.0, "pt={pt}: a shadow=false slab still shadows the floor ({lit:.1} vs {shaded:.1})");
        assert!((hidden - shaded).abs() < 15.0, "pt={pt}: through a camera=false slab, its shadow ({hidden:.1} vs {shaded:.1})");
        assert!((ghost - lit).abs() < 15.0, "pt={pt}: camera=false shadow=false, the lit floor ({ghost:.1} vs {lit:.1})");
        assert!((slab - hidden).abs() > 15.0 && (slab - ghost).abs() > 15.0, "pt={pt}: the visible slab is seen ({slab:.1})");
    }
}

/// Compositor passes (jolteon k53): Blender's Normal / Depth semantics from fast (one sample and a multi-sample
/// final) and pt, which agree with each other; off again, no passes.
#[test]
fn passes_normal_and_depth() {
    let Some(mut s) = session_or_skip() else {
        eprintln!("skipped: no GPU or no test scenes");
        return;
    };
    let scene = ir_scene();
    let mut assets = kiln_render::Assets::new(tmp_dir());
    s.load(&scene, &mut assets).unwrap();
    s.set_frame(0).unwrap();
    let (w, h) = (320u32, 180u32);
    s.render(&RenderRequest::fast(w, h)).unwrap();
    assert!(s.passes().is_none(), "passes are off by default");
    s.set_passes(true);
    let mut got = vec![];
    for req in [RenderRequest::fast(w, h), RenderRequest::fast_final(w, h, 4), RenderRequest::pt(w, h, 4)] {
        let f = s.render(&req).unwrap();
        let p = s.passes().expect("passes").clone();
        let n_px = (w * h) as usize;
        assert_eq!((p.width, p.height, p.normal.len(), p.depth.len()), (f.width, f.height, n_px, n_px));
        // Corner: nothing hit.
        assert_eq!((p.normal[0], p.depth[0]), ([0.0, 0.0, 0.0, 1.0], [1e10, 1e10, 1e10, 1.0]), "{:?}", req.mode);
        // Centre: the cube's front face (camera 6.3 m from its centre), unit normal facing the camera.
        let c = (h / 2 * w + w / 2) as usize;
        let [nx, ny, nz, nw] = p.normal[c];
        assert!(((nx * nx + ny * ny + nz * nz).sqrt() - 1.0).abs() < 1e-3 && nw == 1.0, "{:?}", p.normal[c]);
        assert!(ny < -0.99, "front face normal {:?}", p.normal[c]);
        assert!(p.depth[c][0] > 5.0 && p.depth[c][0] < 6.5 && p.depth[c][0] == p.depth[c][2], "{:?}", p.depth[c]);
        got.push(p);
    }
    // Fast final vs pt: same hits, same camera Z (pt converts its ray distance on the CPU, fast on the GPU).
    let (a, b) = (&got[1], &got[2]);
    let hit = |z: f32| z < 1e10;
    let mismatch = a.depth.iter().zip(&b.depth).filter(|(p, q)| hit(p[0]) != hit(q[0])).count();
    assert!(mismatch * 50 < a.depth.len(), "{mismatch} pixels hit in one mode only");
    let mut rel: Vec<f32> = a
        .depth
        .iter()
        .zip(&b.depth)
        .filter(|(p, q)| hit(p[0]) && hit(q[0]))
        .map(|(p, q)| (p[0] - q[0]).abs() / q[0])
        .collect();
    assert!(rel.len() > 1000, "{} pixels on the cube", rel.len());
    rel.sort_by(f32::total_cmp);
    assert!(rel[rel.len() / 2] < 1e-3, "median relative depth difference {}", rel[rel.len() / 2]);
    s.set_passes(false);
    assert!(s.passes().is_none());
    s.render(&RenderRequest::fast(w, h)).unwrap();
    assert!(s.passes().is_none());
}

#[test]
fn sessions_on_many_threads() {
    if session_or_skip().is_none() {
        eprintln!("skipped: no GPU or no test scenes (set KILN_TEST_SCENES)");
        return;
    }
    const THREADS: usize = 4;
    let req = RenderRequest::fast(64, 36);
    for round in 0..6 {
        let gate = std::sync::Arc::new(std::sync::Barrier::new(THREADS));
        let threads: Vec<_> = (0..THREADS)
            .map(|i| {
                let gate = gate.clone();
                std::thread::spawn(move || {
                    let dir = tmp_dir().join(format!("threads_{round}_{i}"));
                    std::fs::create_dir_all(&dir).unwrap();
                    let mut s = Session::new().unwrap();
                    let mut assets = kiln_render::Assets::new(dir);
                    s.load(&ir_scene(), &mut assets).unwrap();
                    let f = s.render_frame(0, &req).unwrap();
                    assert!(f.rgba.iter().any(|&b| b != 0), "thread {i}: black frame");
                    gate.wait();
                    drop(s);
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
    }
}

/// kiln patch k36: `pt` renders switch EEVEE's world sun (k19) off and fast renders switch it back on, so a fast
/// frame after a path-traced one is bit-identical to the one before. product_pbr's HDRI (Blender's interior.exr)
/// resolves from `KILN_TEST_ENV` (a dir with the converted `world_interior.exr`).
#[test]
fn pt_toggles_world_sun() {
    let Some(mut s) = session_or_skip() else {
        eprintln!("skipped: no GPU or no test scenes (set KILN_TEST_SCENES)");
        return;
    };
    let env = std::env::var_os("KILN_TEST_ENV")
        .map(PathBuf::from)
        .unwrap_or_default();
    if !env.join("world_interior.exr").is_file() {
        eprintln!(
            "skipped: no {} (set KILN_TEST_ENV)",
            env.join("world_interior.exr").display()
        );
        return;
    }
    let mut o = opts();
    o.extras.env_dirs = vec![env];
    s.load_source(Box::new(
        GltfScene::load(&scenes_dir().join("product_pbr"), &o).unwrap(),
    ))
    .unwrap();
    s.set_frame(0).unwrap();
    let fast = RenderRequest::fast(320, 180);
    s.reset_history();
    let a = s.render(&fast).unwrap();
    let p = s.render(&RenderRequest::pt(160, 90, 2)).unwrap();
    assert!(p.rgba.iter().any(|&v| v > 0));
    s.reset_history();
    assert_eq!(s.render(&fast).unwrap().rgba, a.rgba);
}

/// A clear glass cup shaped like product_pbr's: smooth normals, one segment from base to rim, rim normals tilted
/// ~45 degrees up (r 1, wall 0.07, height 2, base 0.1), opening up at the origin, on a uniform white world (a
/// white furnace).
fn glass_cup_scene() -> kiln_ir::Scene {
    use kiln_ir::{Camera, Id, Material, MeshData, Mesh, MeshInst, MeshSrc, ObjKind, Object, PrimData};
    let mut s = kiln_ir::Scene::new("cup");
    s.world.color = [1.0, 1.0, 1.0];
    s.world.strength = 1.0;
    let n = 32u32;
    let (ro, ri, h, base) = (1.0f32, 0.93f32, 2.0f32, 0.1f32);
    let mut p = PrimData::default();
    let ring = |p: &mut PrimData, r: f32, z: f32, nrad: f32, nz: f32| -> u32 {
        let first = p.positions.len() as u32;
        let l = (nrad * nrad + nz * nz).sqrt();
        for i in 0..n {
            let a = std::f32::consts::TAU * i as f32 / n as f32;
            p.positions.push([r * a.cos(), r * a.sin(), z]);
            p.normals.push([nrad / l * a.cos(), nrad / l * a.sin(), nz / l]);
            p.uv0.push([0.0, 0.0]);
        }
        first
    };
    let ob = ring(&mut p, ro, 0.0, 1.0, 0.0); // outer wall, base: radial
    let ot = ring(&mut p, ro, h, 0.75, 0.66); // outer rim: tilted up (product_pbr's glass)
    let it = ring(&mut p, ri, h, -0.65, 0.76); // inner rim
    let ib = ring(&mut p, ri, base, -1.0, 0.0); // inner wall, base
    let odisk = ring(&mut p, ro, 0.0, 0.0, -1.0);
    let idisk = ring(&mut p, ri, base, 0.0, 1.0);
    let centre = |p: &mut PrimData, z: f32, nz: f32| -> u32 {
        p.positions.push([0.0, 0.0, z]);
        p.normals.push([0.0, 0.0, nz]);
        p.uv0.push([0.0, 0.0]);
        p.positions.len() as u32 - 1
    };
    let oc = centre(&mut p, 0.0, -1.0);
    let ic = centre(&mut p, base, 1.0);
    for i in 0..n {
        let j = (i + 1) % n;
        p.indices.extend([ob + i, ob + j, ot + j, ob + i, ot + j, ot + i]); // outer wall, outward
        p.indices.extend([ib + i, it + j, ib + j, ib + i, it + i, it + j]); // inner wall, toward the axis
        p.indices.extend([it + i, ot + i, ot + j, it + i, ot + j, it + j]); // rim, up
        p.indices.extend([oc, odisk + j, odisk + i, ic, idisk + i, idisk + j]); // outer base down, inner base up
    }
    let mat = s.alloc_id();
    let mut m = Material::new(mat, "glass");
    m.base = [1.0, 1.0, 1.0, 1.0];
    m.rough = 0.0;
    m.transmission = 1.0;
    m.ior = 1.5;
    s.materials.push(m);
    let mesh = s.alloc_id();
    s.meshes.push(Mesh {
        id: mesh,
        name: "cup".into(),
        src: MeshSrc::Inline(Box::new(MeshData { prims: vec![p] })),
        mats: vec![mat],
        targets: vec![],
        extras: Default::default(),
    });
    let mut o = Object::new(Id(0), "cup");
    o.kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None });
    s.add_object(o);
    let mut cam = Object::new(Id(0), "Cam");
    cam.kind = ObjKind::Camera(Camera::default());
    cam.xf.pos = [0.0, 0.0, 8.0];
    s.add_object(cam);
    s
}

/// jolteon k58: Cycles' glass closure uses the bump-map-corrected normal (`ensure_valid_specular_reflection`, on by
/// default), so a ray reflecting off a rim whose smooth normal leans far from the face leaves the glass instead of
/// being sent back into it. Clear glass in a white furnace must look like the world; before k58 the path-traced
/// rim came out 178 on a 197 world (Metal), as product_pbr's glass top was far darker than Cycles'.
#[test]
fn glass_rim_in_a_white_furnace() {
    let Some(mut s) = session_or_skip() else {
        eprintln!("skipped: no GPU or no test scenes");
        return;
    };
    let (w, h) = (320usize, 180usize);
    let (rim, inner, bg) = {
        let mut assets = kiln_render::Assets::new(tmp_dir());
        let id = s.load(&glass_cup_scene(), &mut assets).unwrap();
        s.activate(id).unwrap();
        s.set_pt_seed(3);
        let f = s.render(&RenderRequest::pt(w as u32, h as u32, 64)).unwrap();
        let (mut rim, mut nrim, mut inner, mut ninner, mut bg, mut nbg) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for y in 0..h {
            for x in 0..w {
                let p = &f.rgba[(y * w + x) * 4..][..3];
                let l = 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                // The rim (radius 1 at distance 6) is ~74 px from the centre, the inner base ~52 px.
                let r = ((x as f64 + 0.5 - w as f64 / 2.0).powi(2) + (y as f64 + 0.5 - h as f64 / 2.0).powi(2)).sqrt();
                if (66.0..80.0).contains(&r) {
                    (rim, nrim) = (rim + l, nrim + 1.0);
                } else if r < 45.0 {
                    (inner, ninner) = (inner + l, ninner + 1.0);
                } else if r > 84.0 {
                    (bg, nbg) = (bg + l, nbg + 1.0);
                }
            }
        }
        (rim / nrim, inner / ninner, bg / nbg)
    };
    eprintln!("glass cup in a white furnace: rim {rim:.1}, inside {inner:.1}, world {bg:.1}");
    assert!(bg > 150.0, "the white world ({bg:.1})");
    assert!((rim - bg).abs() < 6.0, "the glass rim is the world's brightness ({rim:.1} vs {bg:.1})");
    assert!((inner - bg).abs() < 6.0, "through the glass base, the world ({inner:.1} vs {bg:.1})");
}

/// A unit cube on the origin under a white world, seen from 8 m above; `ink` adds an inverted-hull outline (0.1 m,
/// Kiln's `ink`: unlit black + single-sided).
fn inked_cube_scene(ink: bool) -> kiln_ir::Scene {
    use kiln_ir::{Camera, Id, Material, MeshData, Mesh, MeshInst, MeshSrc, ObjKind, Object, Outline, PrimData};
    let mut s = kiln_ir::Scene::new("inked_cube");
    s.render.res = [160, 160]; // the camera fits this aspect; the test renders 160 x 160
    s.world.color = [1.0, 1.0, 1.0];
    s.world.strength = 1.0;
    let mut p = PrimData::default();
    for (n, u, v) in [([1.0f32, 0.0, 0.0], [0.0f32, 1.0, 0.0], [0.0f32, 0.0, 1.0]), ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]), ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0])] {
        for sign in [1.0f32, -1.0] {
            let first = p.positions.len() as u32;
            for (a, b) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                // u x v = n, so (u, v) counter-clockwise faces +n; mirroring u keeps the -n face counter-clockwise.
                p.positions.push(std::array::from_fn(|k| 0.5 * (sign * n[k] + sign * a * u[k] + b * v[k])));
                p.normals.push(n.map(|c| sign * c));
                p.uv0.push([0.0, 0.0]);
            }
            p.indices.extend([first, first + 1, first + 2, first, first + 2, first + 3]);
        }
    }
    let grey = s.alloc_id();
    let mut m = Material::new(grey, "grey");
    m.base = [0.5, 0.5, 0.5, 1.0];
    m.rough = 0.8;
    s.materials.push(m);
    let ink_id = s.alloc_id();
    let mut k = Material::new(ink_id, "ink");
    k.base = [0.0, 0.0, 0.0, 1.0];
    k.cull = true;
    k.unlit = true;
    s.materials.push(k);
    let mesh = s.alloc_id();
    s.meshes.push(Mesh {
        id: mesh,
        name: "cube".into(),
        src: MeshSrc::Inline(Box::new(MeshData { prims: vec![p] })),
        mats: if ink { vec![grey, ink_id] } else { vec![grey] },
        targets: vec![],
        extras: Default::default(),
    });
    let outline = ink.then(|| Outline { thickness: 0.1, ink: Some(ink_id), ..Default::default() });
    let mut o = Object::new(Id(0), "cube");
    o.kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline });
    s.add_object(o);
    let mut cam = Object::new(Id(0), "Cam");
    cam.kind = ObjKind::Camera(Camera::default());
    cam.xf.pos = [0.0, 0.0, 8.0];
    s.add_object(cam);
    s
}

/// jolteon k61: outline ink is camera-only. A bounce ray leaving an inked object meets the object's own hull from
/// inside, where the reversed hull is front-facing, and saw unlit black, so inked objects got no world (or any
/// indirect) light in the path tracer (p2-shorts bus-ark: pt SSIM .894 -> .966 vs Blender's EEVEE). The top face
/// must be as bright with the outline as without, and the camera must still see the hull's rim.
#[test]
fn inked_cube_is_lit_by_the_world_in_pt() {
    let Some(mut s) = session_or_skip() else {
        eprintln!("skipped: no GPU or no test scenes");
        return;
    };
    let (w, h) = (160usize, 160usize);
    let mut measure = |ink: bool| -> (f64, f64, f64) {
        let mut assets = kiln_render::Assets::new(tmp_dir());
        let id = s.load(&inked_cube_scene(ink), &mut assets).unwrap();
        s.activate(id).unwrap();
        s.set_pt_seed(5);
        let f = s.render(&RenderRequest::pt(w as u32, h as u32, 32)).unwrap();
        // Mean luminance by distance from the centre along the four half-axes (|across| < 6 px). The top face reaches
        // ~14.8 px (0.5 m at 7.5 m, 50 mm lens on a 36 mm sensor); the ink rim is the 1-2 px just outside it.
        let mut prof = [(0.0f64, 0.0f64); 32];
        for y in 0..h {
            for x in 0..w {
                let p = &f.rgba[(y * w + x) * 4..][..3];
                let l = 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                let (dx, dy) = ((x as f64 + 0.5 - w as f64 / 2.0).abs(), (y as f64 + 0.5 - h as f64 / 2.0).abs());
                let (along, across) = (dx.max(dy), dx.min(dy));
                if across < 6.0 && along < 32.0 {
                    let b = &mut prof[along as usize];
                    (b.0, b.1) = (b.0 + l, b.1 + 1.0);
                }
            }
        }
        let m = |r: std::ops::Range<usize>| prof[r].iter().map(|b| b.0 / b.1).collect::<Vec<_>>();
        let mean = |v: Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
        (mean(m(0..10)), m(12..20).into_iter().fold(f64::MAX, f64::min), mean(m(22..32)))
    };
    let (plain, _, _) = measure(false);
    let (top, rim, bg) = measure(true);
    eprintln!("inked cube in a white world (pt): top face {top:.1} (no outline {plain:.1}), rim {rim:.1}, world {bg:.1}");
    assert!(plain > 60.0, "the world lights the plain cube ({plain:.1})");
    assert!(top > 0.9 * plain, "the outline must not shadow its own object from the world ({top:.1} vs {plain:.1})");
    assert!(rim < 0.5 * bg, "the camera still sees the ink rim ({rim:.1} vs world {bg:.1})");
}

/// jolteon k62: fast mode's GPU bloom (k08) is Blender's compositor Glare Bloom, as the path tracer's (kiln-comp,
/// Blender-exact since k54): the same hot spot on black must glow alike in both. k08 spread each upsample over the
/// smaller level's pixels (a wider glow) and weighed the Karis average per group.
#[test]
fn fast_bloom_glows_like_kiln_comps_blender_bloom() {
    use kiln_ir::{Bloom, Camera, Id, Material, MeshData, Mesh, MeshInst, MeshSrc, ObjKind, Object, PrimData};
    let Some(mut s) = session_or_skip() else {
        eprintln!("skipped: no GPU or no test scenes");
        return;
    };
    let (w, h) = (320usize, 180usize);
    let mut sc = kiln_ir::Scene::new("bloom_dot");
    sc.render.res = [w as u32, h as u32];
    sc.render.view = "Standard".into();
    // k8mg_r1's `bloom strength=0.8 size=0.6`.
    sc.render.bloom = Some(Bloom { threshold: 1.0, smooth: 0.1, strength: 0.8, size: 0.6, max: 0.0, sat: 1.0, tint: [1.0; 3] });
    sc.world.color = [0.0; 3];
    sc.world.strength = 0.0;
    let mut p = PrimData::default();
    for (x, y) in [(-0.1f32, -0.1f32), (0.1, -0.1), (0.1, 0.1), (-0.1, 0.1)] {
        p.positions.push([x, y, 0.0]);
        p.normals.push([0.0, 0.0, 1.0]);
        p.uv0.push([0.0, 0.0]);
    }
    p.indices.extend([0, 1, 2, 0, 2, 3]);
    let hot = sc.alloc_id();
    let mut m = Material::new(hot, "hot");
    m.base = [0.0, 0.0, 0.0, 1.0];
    m.emit = [1.0, 0.9, 0.8];
    m.emit_strength = 40.0;
    sc.materials.push(m);
    let mesh = sc.alloc_id();
    sc.meshes.push(Mesh {
        id: mesh,
        name: "dot".into(),
        src: MeshSrc::Inline(Box::new(MeshData { prims: vec![p] })),
        mats: vec![hot],
        targets: vec![],
        extras: Default::default(),
    });
    let mut o = Object::new(Id(0), "dot");
    o.kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None });
    sc.add_object(o);
    let mut cam = Object::new(Id(0), "Cam");
    cam.kind = ObjKind::Camera(Camera::default());
    cam.xf.pos = [0.0, 0.0, 8.0];
    sc.add_object(cam);
    let mut assets = kiln_render::Assets::new(tmp_dir());
    let id = s.load(&sc, &mut assets).unwrap();
    s.activate(id).unwrap();
    s.set_pt_seed(7);
    // Mean luminance per 1 px ring around the centre (the 0.2 m square is ~4 px across).
    let rings = |f: &kiln_render::Frame| -> Vec<f64> {
        let mut acc = vec![(0.0f64, 0.0f64); 64];
        for y in 0..h {
            for x in 0..w {
                let p = &f.rgba[(y * w + x) * 4..][..3];
                let l = 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                let r = ((x as f64 + 0.5 - w as f64 / 2.0).powi(2) + (y as f64 + 0.5 - h as f64 / 2.0).powi(2)).sqrt();
                if (r as usize) < acc.len() {
                    let b = &mut acc[r as usize];
                    (b.0, b.1) = (b.0 + l, b.1 + 1.0);
                }
            }
        }
        acc.iter().map(|b| b.0 / b.1.max(1.0)).collect()
    };
    let fast = rings(&s.render(&RenderRequest::fast_final(w as u32, h as u32, 8)).unwrap());
    let pt = rings(&s.render(&RenderRequest::pt(w as u32, h as u32, 16)).unwrap());
    // Metal: k08 r36 81.9 / r48 56.7 / r60 40.1, k62 74.7 / 48.8 / 33.0, kiln-comp 70.5 / 45.9 / 31.1; the rest is the
    // input (fast reconstructs with a 1.5 px Gaussian film filter).
    let at = [8usize, 12, 18, 26, 36, 48, 60];
    let pairs: Vec<String> = at.iter().map(|&r| format!("r{r} {:.1}/{:.1}", fast[r], pt[r])).collect();
    eprintln!("bloom glow fast/pt: {}", pairs.join(", "));
    for &r in &at {
        assert!(pt[r] > 2.0, "pt (kiln-comp) glows at {r} px ({:.1})", pt[r]);
        let d = (fast[r] - pt[r]).abs();
        assert!(d < 0.10 * pt[r] + 1.5, "fast bloom at {r} px {:.1} vs kiln-comp's {:.1}", fast[r], pt[r]);
    }
}

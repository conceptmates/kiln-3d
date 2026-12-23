//! Warm-session round trip against a real Blender (GPU): `cargo test -p kiln-bridge -- --ignored`,
//! Skips (passes) when Blender is not installed.
use kiln_bridge::session::{find_blender, BlenderSession, SessionCfg};
use std::path::Path;

const SRC: &str = r#"kiln 1
scene t
timeline fps=24 frames=1..2
render mode=blender res=320x180
world color=0.2,0.2,0.25 strength=1
mat red base=0.8,0.1,0.1 rough=0.4
mesh Box cube size=1 mat=red
obj A mesh=Box pos=0,0,0.5
light Sun sun strength=3 rot=40,0,30
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
"#;

#[test]
#[ignore = "needs Blender + GPU"]
fn load_apply_render() {
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    let work = std::env::temp_dir().join(format!("kiln-bridge-it-{}", std::process::id()));
    let cfg = SessionCfg {
        work: work.clone(),
        ..SessionCfg::default()
    };
    let s = kiln_lang::parse(SRC).unwrap();
    let mut ss = BlenderSession::start(cfg).unwrap();
    let l = ss.load(&s, Path::new(".")).unwrap();
    assert!(l.warn.is_empty(), "{:?}", l.warn);
    let mut s2 = s.clone();
    s2.objects[0].xf.pos[0] = 0.5;
    s2.materials[0].base = [0.1, 0.8, 0.1, 1.0];
    let a = ss.apply(&s2, None).unwrap();
    assert!(a.reloaded.is_none());
    let pos = ss
        .run_bpy("print('hi'); RESULT = list(bpy.data.objects['A'].location)")
        .unwrap();
    assert_eq!(pos["stdout"], "hi\n", "{pos}");
    assert!(ss.alive() && ss.pid() > 0);
    assert!(
        (pos["result"][0].as_f64().unwrap() - 0.5).abs() < 1e-5,
        "{pos}"
    );
    let r = ss.render(&[1], "eevee", 4, &work.join("out")).unwrap();
    assert!(r.files[0].is_file());
    ss.invalidate();
    assert!(ss.scene().is_none() && ss.apply(&s2, None).is_err());
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// `run` snippets (agent test v2: `cam = ...`, `del os`, `K.x = ...`) never break the runtime:
/// each runs in its own namespace and rebound runtime globals are restored, so the next load works.
#[test]
#[ignore = "needs Blender + GPU"]
fn run_snippets_cannot_break_the_runtime() {
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    let work = std::env::temp_dir().join(format!("kiln-bridge-run-{}", std::process::id()));
    let cfg = SessionCfg {
        work: work.clone(),
        ..SessionCfg::default()
    };
    let src = SRC.replace(
        "obj A mesh=Box pos=0,0,0.5",
        "obj A mesh=Box pos=0,0,0.5\nobj B mesh=Box pos=2,0,0.5 shadow=false camera=false x={\"hide_select\":true,\"note\":\"data\"}",
    );
    let s = kiln_lang::parse(&src).unwrap();
    let mut ss = BlenderSession::start(cfg).unwrap();
    ss.load(&s, Path::new(".")).unwrap();
    // ray visibility and flat x= keys reach Blender; unknown flat keys stay data
    let v = ss
        .run_bpy("b = D.objects['B']; RESULT = [b.visible_shadow, b.visible_camera, b.hide_select, D.objects['A'].visible_shadow]")
        .unwrap();
    assert_eq!(
        v["result"],
        serde_json::json!([false, false, true, true]),
        "{v}"
    );
    // snippets that shadow runtime calls, delete names and rebind module globals
    for code in [
        "cam = D.objects['Cam']; xf = 1; obj = None; S = 0; print(type(cam).__name__)",
        "del os, bpy\nimport kiln_rt; print(callable(kiln_rt.cam))",
        "K.cam = 5; K.mesh_obj = None",
    ] {
        let r = ss.run_bpy(code).unwrap();
        assert!(r["stdout"].as_str().is_some(), "{r}");
    }
    let r = ss
        .run_bpy("print(callable(K.cam), callable(K.mesh_obj), type(K.S).__name__)")
        .unwrap();
    assert_eq!(r["stdout"], "True True _S\n", "{r}");
    // a full reload and an incremental apply both still work
    ss.invalidate();
    ss.load(&s, Path::new(".")).unwrap();
    let mut s2 = s.clone();
    s2.objects[0].xf.pos[0] = 0.25;
    s2.objects[1].shadow = true;
    ss.apply(&s2, None).unwrap();
    let v = ss
        .run_bpy("RESULT = [round(D.objects['A'].location.x, 3), D.objects['B'].visible_shadow]")
        .unwrap();
    assert_eq!(v["result"], serde_json::json!([0.25, true]), "{v}");
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// k76: a 3-key cubic track reaches Blender with its IR tangents (FREE handles a third of the way to the neighbours),
/// so the F-curve is the IR's Hermite spline (glTF CUBICSPLINE, tangents per second), as kiln-io's glTF export and
/// the native renderer play it. Before, Blender auto-clamped the handles: the middle key's tangent was ignored.
#[test]
#[ignore = "needs Blender + GPU"]
fn cubic_track_keeps_ir_tangents() {
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    const CUBIC: &str = r#"kiln 1
scene c
timeline fps=24 frames=0..30
render mode=blender res=64x64
mat red base=0.8,0.1,0.1
mesh Box cube size=1 mat=red
obj A mesh=Box
cam Cam pos=0,-6,1 rot=85,0,0
clip move
track move A.pos cubic 0:0,0,0/0,0,0/12,0,0 10:5,1,0/2,0,1/-3,0,2 30:0,0,0/4,-1,0/0,0,0
"#;
    let work = std::env::temp_dir().join(format!("kiln-bridge-cubic-{}", std::process::id()));
    let cfg = SessionCfg {
        work: work.clone(),
        ..SessionCfg::default()
    };
    let s = kiln_lang::parse(CUBIC).unwrap();
    let t = &s.clips[0].tracks[0];
    let fps = 24.0f64;
    // the IR spline (kiln-io export.rs euler_keys / glTF CUBICSPLINE)
    let hermite = |f: f64, i: usize| -> f64 {
        let k = t.times.iter().rposition(|x| (*x as f64) <= f).unwrap().min(t.times.len() - 2);
        let (t0, t1) = (t.times[k] as f64, t.times[k + 1] as f64);
        let at = |k: usize, j: usize| t.values[(k * 3 + j) * 3 + i] as f64;
        let (dt, u) = ((t1 - t0) / fps, (f - t0) / (t1 - t0));
        let (u2, u3) = (u * u, u * u * u);
        (2.0 * u3 - 3.0 * u2 + 1.0) * at(k, 1)
            + (u3 - 2.0 * u2 + u) * dt * at(k, 2)
            + (-2.0 * u3 + 3.0 * u2) * at(k + 1, 1)
            + (u3 - u2) * dt * at(k + 1, 0)
    };
    let mut ss = BlenderSession::start(cfg).unwrap();
    ss.load(&s, Path::new(".")).unwrap();
    let r = ss
        .run_bpy(
            "ad = bpy.data.objects['A'].animation_data\n\
             fcs = {fc.array_index: fc for fc in K._fcurves(ad) if fc.data_path == 'location'}\n\
             RESULT = [[fcs[i].evaluate(f) for i in range(3)] for f in (3.0, 7.5, 10.0, 14.0, 22.0)]",
        )
        .unwrap();
    let got = r["result"].as_array().unwrap_or_else(|| panic!("{r}"));
    for (row, f) in got.iter().zip([3.0, 7.5, 10.0, 14.0, 22.0]) {
        for (i, b) in row.as_array().unwrap().iter().enumerate() {
            let (b, want) = (b.as_f64().unwrap(), hermite(f, i));
            assert!((b - want).abs() < 1e-3, "frame {f} axis {i}: Blender {b:.4}, IR spline {want:.4}");
        }
    }
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// Tracks on the joints of an imported rig reach Blender's pose bones. `track()` knew objects only, so a rig kept its
/// rest pose (or the asset's own clip) in Blender while the native renderers played the scene's keys. The importer turns
/// bones away from their joints, so the test compares what no such turn changes: the angle between two poses.
#[test]
#[ignore = "needs Blender + GPU"]
fn joint_tracks_key_pose_bones() {
    use kiln_ir::*;
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    let work = std::env::temp_dir().join(format!("kiln-bridge-joint-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let mut s = Scene::new("rig");
    let add = |s: &mut Scene, name: &str, kind: ObjKind, parent: Option<Id>, pos: [f32; 3], rot: [f32; 3]| {
        let mut o = Object::new(Id(0), name);
        o.kind = kind;
        o.parent = parent;
        o.xf = Transform { pos, rot: rot.map(f32::to_radians), ..Transform::default() };
        s.add_object(o)
    };
    let root = add(&mut s, "root", ObjKind::Empty, None, [0.0; 3], [0.0, 0.0, 30.0]);
    let b0 = add(&mut s, "upper", ObjKind::Empty, Some(root), [0.0; 3], [0.0, 5.0, 0.0]);
    let b1 = add(&mut s, "lower", ObjKind::Empty, Some(b0), [0.0, 0.0, 1.0], [0.0, 15.0, 0.0]);
    let (mesh, skin) = (s.alloc_id(), s.alloc_id());
    s.meshes.push(Mesh {
        id: mesh,
        name: "strip".into(),
        src: MeshSrc::Inline(Box::new(MeshData {
            prims: vec![PrimData {
                positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 2.0], [1.0, 0.0, 2.0]],
                normals: vec![[0.0, -1.0, 0.0]; 4],
                joints: vec![[0, 1, 0, 0]; 4],
                weights: vec![[1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]],
                indices: vec![0, 1, 2, 2, 1, 3],
                ..Default::default()
            }],
        })),
        mats: vec![],
        targets: vec![],
        extras: Extras::new(),
    });
    let inst = MeshInst { mesh, skin: Some(skin), morph: vec![], outline: None };
    add(&mut s, "Strip", ObjKind::Mesh(inst), Some(root), [0.0; 3], [0.0; 3]);
    s.skins.push(Skin { id: skin, name: "rig".into(), joints: vec![b0, b1], root: Some(b0), ibm: Ibm::Rest });
    let glb = work.join("rig.glb");
    kiln_io::export::export_glb(&s, &mut kiln_io::glb::Assets::new(&work), &glb).unwrap();
    // the rig as an asset, with the scene's own cubic keys on its lower joint
    let mut s = kiln_io::import::import_gltf(&glb, &Default::default()).unwrap().scene;
    let target = s.objects.iter().find(|o| o.name == "lower").unwrap().id;
    let id = s.alloc_id();
    let values = [[0.0; 3], [0.0, 15.0, 0.0], [90.0, 0.0, 0.0], [0.0, 0.0, 40.0], [50.0, 15.0, 20.0], [0.0; 3]].concat();
    let values: Vec<f32> = values.into_iter().map(f32::to_radians).collect();
    let keys = Track { target, prop: Prop::Rot, interp: Interp::Cubic, times: vec![0.0, 24.0], values: values.clone() };
    s.clips.push(Clip { id, name: "keys".into(), src: None, bind: vec![], tracks: vec![keys], extras: Extras::new() });
    s.timeline.fps = 24.0;
    s.timeline.end = 24;
    // the IR curve: glTF CUBICSPLINE over one second, as the native renderers play it
    let quat = |f: f64| -> [f64; 4] {
        let (u, at) = (f / 24.0, |k: usize, j: usize, i: usize| f64::from(values[(k * 3 + j) * 3 + i]));
        let (u2, u3) = (u * u, u * u * u);
        let [x, y, z] = [0, 1, 2].map(|i| {
            let v = (2.0 * u3 - 3.0 * u2 + 1.0) * at(0, 1, i) + (u3 - 2.0 * u2 + u) * at(0, 2, i)
                + (3.0 * u2 - 2.0 * u3) * at(1, 1, i) + (u3 - u2) * at(1, 0, i);
            (v / 2.0).sin_cos()
        });
        let ((sx, cx), (sy, cy), (sz, cz)) = (x, y, z);
        [cx * cy * cz + sx * sy * sz, sx * cy * cz - cx * sy * sz, cx * sy * cz + sx * cy * sz, cx * cy * sz - sx * sy * cz]
    };
    let turn = |f: f64| {
        let (a, b) = (quat(0.0), quat(f));
        (2.0 * a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>().abs().min(1.0).acos()).to_degrees()
    };
    let cfg = SessionCfg { work: work.clone(), ..SessionCfg::default() };
    let mut ss = BlenderSession::start(cfg).unwrap();
    ss.load(&s, &work).unwrap();
    let r = ss
        .run_bpy(
            "an, bn = K.S.bones['lower']\nq = []\nfor f in (0, 6, 15, 24):\n    bpy.context.scene.frame_set(f)\n    \
             q.append(bpy.data.objects[an].pose.bones[bn].matrix_basis.to_quaternion())\n\
             RESULT = [math.degrees(2 * math.acos(min(1.0, abs(q[0].dot(x))))) for x in q[1:]]",
        )
        .unwrap();
    let got = r["result"].as_array().unwrap_or_else(|| panic!("{r}"));
    for (b, f) in got.iter().zip([6.0, 15.0, 24.0]) {
        let (b, want) = (b.as_f64().unwrap(), turn(f));
        eprintln!("frame {f}: Blender {b:.3}, Kiln {want:.3} degrees");
        assert!(want > 5.0 && (b - want).abs() < 0.05, "frame {f}: Blender {b:.3}, Kiln {want:.3} degrees");
    }
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// Physics reaches Blender as keyframes and shape keys: the same motion as the bake every other renderer plays.
#[test]
fn physics_plays_as_baked() {
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    const PHYS: &str = r#"kiln 1
scene p
timeline fps=24 frames=0..30
render mode=blender res=64x64
mesh Box cube size=0.4
mesh Sheet plane size=1
mesh Floor plane size=8
obj Floor mesh=Floor
obj Pivot pos=1,0,0 rot=0,0,30
obj A mesh=Box parent=Pivot pos=0,0,1 rot=20,30,0 scale=1,0.5,1.5
obj Cloth mesh=Sheet pos=0,0,1.2
obj Ball mesh=Box pos=0,0,0.4
cam Cam pos=0,-6,1 rot=85,0,0
body Floor passive
body Ball passive
body A active
cloth Cloth cotton detail=0.1
"#;
    let work = std::env::temp_dir().join(format!("kiln-bridge-phys-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let s = kiln_lang::parse(PHYS).unwrap();
    let b = kiln_io::phys::bake(&s, &mut kiln_io::glb::Assets::new(&work), kiln_io::phys::Cache::Off).unwrap();
    let mut ss = BlenderSession::start(SessionCfg {
        work: work.clone(),
        ..SessionCfg::default()
    })
    .unwrap();
    let l = ss.load(&s, &work).unwrap();
    assert!(l.warn.is_empty(), "{:?}", l.warn);
    let r = ss
        .run_bpy(
            "R = []\nfor f in (0, 9, 17, 30):\n    C.scene.frame_set(f)\n    dg = C.evaluated_depsgraph_get()\n    \
             a = D.objects['A'].evaluated_get(dg); m = D.objects['Cloth'].evaluated_get(dg)\n    \
             w = m.matrix_world\n    R.append([list(a.matrix_basis.translation), [list(w @ v.co) for v in m.data.vertices]])\nRESULT = R",
        )
        .unwrap();
    let rows = r["result"].as_array().unwrap_or_else(|| panic!("{r}"));
    let find = |n: &str| b.scene.objects.iter().find(|o| o.name == n).unwrap();
    let track = |n: &str, p: kiln_ir::Prop| {
        let id = find(n).id;
        let t = b.scene.clips.iter().flat_map(|c| &c.tracks);
        t.into_iter().find(|t| t.target == id && t.prop == p).unwrap()
    };
    let pos = track("A", kiln_ir::Prop::Pos);
    let kiln_ir::ObjKind::Mesh(mi) = &find("Cloth").kind else { panic!() };
    let mesh = b.scene.meshes.iter().find(|m| m.id == mi.mesh).unwrap();
    let kiln_ir::MeshSrc::Inline(d) = &mesh.src else { panic!() };
    let w = track("Cloth", kiln_ir::Prop::Morph);
    let mut worst = [0f64; 2];
    for (row, f) in rows.iter().zip([0.0f32, 9.0, 17.0, 30.0]) {
        let want = kiln_io::extras::sample(pos, f);
        for i in 0..3 {
            worst[0] = worst[0].max((row[0][i].as_f64().unwrap() - want[i] as f64).abs());
        }
        let weights = kiln_io::extras::sample(w, f);
        let p = &d.prims[0];
        let vs = row[1].as_array().unwrap();
        assert_eq!(vs.len(), p.positions.len());
        for (k, v) in vs.iter().enumerate() {
            for i in 0..3 {
                let mut x = p.positions[k][i];
                for (t, m) in weights.iter().zip(&p.targets) {
                    x += t * m.positions[k][i];
                }
                x += [0.0, 0.0, 1.2][i];
                worst[1] = worst[1].max((v[i].as_f64().unwrap() - x as f64).abs());
            }
        }
    }
    println!("Blender vs bake: body {:.2e} m, cloth {:.2e} m", worst[0], worst[1]);
    assert!(worst[0] < 1e-5 && worst[1] < 1e-5, "{worst:?}");
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

/// Fur in Blender: it bends with a body moved by bones or shape keys, takes the texture under its root, and follows
/// visibility edits and tracks. Nothing is rendered.
#[test]
#[ignore = "needs Blender"]
fn fur_goes_where_its_body_goes() {
    use kiln_ir::*;
    if find_blender(None).is_err() {
        kiln_skip::skip("no Blender");
        return;
    }
    let work = std::env::temp_dir().join(format!("kiln-bridge-fur-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let cfg = SessionCfg { work: work.clone(), ..SessionCfg::default() };
    let mut ss = BlenderSession::start(cfg).unwrap();
    let png = work.join("t.png");
    ss.run_bpy(&format!(
        "im = D.images.new('t', 2, 2); im.pixels = [1, 0, 0, 1] * 4; im.filepath_raw = r'{}'; im.file_format = 'PNG'; im.save()",
        png.display()
    ))
    .unwrap();
    // a strip from z = 1 to 3 that two bones share, and a triangle with a shape key 1 m up
    let src = "kiln 1\nscene f\ntimeline fps=24 frames=1..10\nmat fur base_tex=\"t.png\" rough=0.4\nmesh strip plane\nmesh tri plane\n\
        world fog=0.3 fog_min=-3,-3,0 fog_max=3,3,3\nobj Rig pos=1,0,0\nbone Rig.upper head=0,0,1 tail=0,0,2\n\
        bone Rig.lower head=0,0,2 tail=0,0,3 parent=upper connect\npose Rig.lower frame=1 rot=0,0,0\npose Rig.lower frame=10 rot=80,0,0\n\
        obj Arm mesh=strip parent=Rig armature=Rig\nobj Tri mesh=tri pos=4,0,0 camera=false\n\
        strands Arm count=400 length=0.1 mat=fur\nstrands Tri count=30 length=0.1 blade=true mat=fur\n\
        clip c\ntrack c Tri.vis step 1:1 5:0\n";
    let mut s = kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"));
    let rows = 21u32;
    let p = PrimData {
        positions: (0..rows * 2).map(|i| [if i % 2 == 0 { -0.2 } else { 0.2 }, 0.0, 1.0 + (i / 2) as f32 * 0.1]).collect(),
        joints: vec![[0, 1, 0, 0]; rows as usize * 2],
        weights: (0..rows * 2).map(|i| { let w = ((i / 2) as f32 * 0.1 - 0.5).clamp(0.0, 1.0); [1.0 - w, w, 0.0, 0.0] }).collect(),
        indices: (0..rows - 1).flat_map(|r| [0, 1, 3, 0, 3, 2].map(|k| k + 2 * r)).collect(),
        ..PrimData::default()
    };
    let t = PrimData {
        positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        targets: vec![MorphData { positions: vec![[0., 0., 1.]; 3], ..MorphData::default() }],
        ..PrimData::default()
    };
    s.meshes[0].src = MeshSrc::Inline(Box::new(MeshData { prims: vec![p] }));
    s.meshes[0].extras.insert("kiln_joints".into(), serde_json::json!(["upper", "lower"]));
    s.meshes[1].src = MeshSrc::Inline(Box::new(MeshData { prims: vec![t] }));
    s.meshes[1].targets = vec!["up".into()];
    for o in &mut s.objects {
        if let ObjKind::Mesh(m) = &mut o.kind {
            if o.name == "Tri" {
                m.morph = vec![1.0];
            }
        }
    }
    let l = ss.load(&s, &work).unwrap();
    assert!(l.warn.is_empty() && l.notes.is_empty(), "{:?} {:?}", l.warn, l.notes);
    // farthest root from the bent surface, spread of the strand's first piece against the rest, highest root in y
    let look = "import numpy as np\ndef at(name, body, f, per):\n    C.scene.frame_set(f); dg = C.evaluated_depsgraph_get()\n    \
        o = D.objects[name].evaluated_get(dg); b = D.objects[body].evaluated_get(dg)\n    \
        d = o.data; src = d.points if o.type == 'CURVES' else d.vertices\n    \
        v = np.array([tuple(x.position if o.type == 'CURVES' else x.co) for x in src]).reshape(-1, per, 3)\n    \
        r = v[:, 0] if o.type == 'CURVES' else (v[:, 0] + v[:, 1]) / 2\n    \
        far = max(float((b.closest_point_on_mesh(tuple(q))[1] - __import__('mathutils').Vector(q)).length) for q in r)\n    \
        return far, np.linalg.norm(v[:, 1] - v[:, 0], axis=1), r\n\
        a, b = at('Arm.strands0', 'Arm', 1, 6), at('Arm.strands0', 'Arm', 10, 6)\n\
        t = at('Tri.strands0', 'Tri', 1, 11)\nD.objects['Tri'].data.shape_keys.key_blocks[1].value\n\
        m = D.objects['Arm.strands0'].active_material.node_tree\nhair = next(n for n in m.nodes if n.type == 'BSDF_HAIR_PRINCIPLED')\n\
        tex = next(n for n in m.nodes if n.type == 'TEX_IMAGE')\n\
        tri = D.objects['Tri.strands0']\nhid = []\nfor f in (1, 6):\n    C.scene.frame_set(f); hid.append(tri.hide_render)\n\
        RESULT = [a[0], b[0], float(abs(a[1] - b[1]).max()), float(np.linalg.norm(a[2] - b[2], axis=1).max()), t[0], float(t[2][:, 2].min()), \
        tex.inputs['Vector'].links[0].from_node.attribute_name, hair.inputs['Color'].is_linked, hid, tri.visible_camera, len(D.objects['Arm.strands0'].data.curves)]";
    let r = ss.run_bpy(look).unwrap();
    let r = r["result"].as_array().unwrap_or_else(|| panic!("{r}")).clone();
    println!("{r:?}");
    let n = |i: usize| r[i].as_f64().unwrap();
    assert!(n(0) < 1e-4 && n(1) < 1e-4, "roots stay on the skin: {r:?}");
    assert!(n(2) < 1e-4, "no strand is stretched: {r:?}");
    assert!(n(3) > 0.5, "the arm did bend: {r:?}");
    assert!(n(4) < 1e-4 && n(5) > 0.99, "shape key: {r:?}");
    assert_eq!((r[6].as_str(), r[7].as_bool()), (Some("kiln_uv"), Some(true)));
    assert_eq!(r[8], serde_json::json!([false, true]), "hidden with its body");
    assert_eq!((r[9].as_bool(), r[10].as_i64()), (Some(false), Some(400)));

    // live: hide the arm, take the fog's box away, then the arm itself
    let mut s2 = s.clone();
    s2.objects.iter_mut().find(|o| o.name == "Arm").unwrap().visible = false;
    s2.world.fog = None;
    assert!(ss.apply(&s2, None).unwrap().reloaded.is_none());
    let r = ss.run_bpy("RESULT = [D.objects['Arm.strands0'].hide_render, 'KilnFog' in D.objects]").unwrap();
    assert_eq!(r["result"], serde_json::json!([true, false]));
    let mut s3 = s2.clone();
    s3.objects.retain(|o| o.name != "Arm");
    assert!(ss.apply(&s3, None).unwrap().reloaded.is_none());
    let r = ss.run_bpy("RESULT = [o.name for o in D.objects if 'Arm' in o.name]").unwrap();
    assert_eq!(r["result"], serde_json::json!([]));
    ss.close().unwrap();
    let _ = std::fs::remove_dir_all(&work);
}

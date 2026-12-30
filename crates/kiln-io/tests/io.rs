//! Synthetic round trip covering every IR feature: IR -> GLB + extras.json -> IR, then .kiln text.
use kiln_io::glb::Assets;
use kiln_ir::math;
use kiln_ir::*;
use serde_json::json;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn xf(pos: [f32; 3], deg: [f32; 3], scale: [f32; 3]) -> Transform {
    Transform {
        pos,
        rot: deg.map(f32::to_radians),
        scale,
    }
}

fn add(s: &mut Scene, name: &str, kind: ObjKind, parent: Option<Id>, t: Transform) -> Id {
    let mut o = Object::new(Id(0), name);
    o.kind = kind;
    o.parent = parent;
    o.xf = t;
    s.add_object(o)
}

fn track(target: Id, prop: Prop, interp: Interp, times: &[f32], values: &[f32]) -> Track {
    Track {
        target,
        prop,
        interp,
        times: times.to_vec(),
        values: values.to_vec(),
    }
}

fn synth() -> Scene {
    let mut s = Scene::new("synth");
    s.timeline.fps = 24.0;
    s.timeline.end = 23;
    s.render.mode = Mode::Fast;
    s.render.res = [1280, 720];
    s.render.spp = 16;
    s.render.view = "Standard".into();
    s.render.exposure = 0.5;
    s.render.bloom = Some(Bloom {
        threshold: 0.8,
        strength: 0.5,
        max: 4.0,
        ..Default::default()
    });
    s.render
        .extras
        .insert("eevee".into(), json!({"use_raytracing": true}));
    s.world.hdri = Some("sky.exr".into());
    s.world.strength = 0.7;
    s.world.rot = [0.0, 0.0, 1.0];
    s.extras.insert("note_for_bridge".into(), json!({"k": 1}));

    let ramp = s.alloc_id();
    s.ramps.push(Ramp {
        id: ramp,
        name: "toon".into(),
        interp: RampInterp::Constant,
        stops: vec![
            Stop {
                pos: 0.0,
                color: [0.2, 0.2, 0.25, 1.0],
            },
            Stop {
                pos: 0.5,
                color: [1.0; 4],
            },
        ],
    });
    let red = s.alloc_id();
    let mut m = Material::new(red, "red");
    (
        m.base,
        m.rough,
        m.clearcoat,
        m.ior,
        m.transmission,
        m.specular,
    ) = ([0.8, 0.1, 0.1, 1.0], 0.3, 0.5, 1.4, 0.2, 0.8);
    (m.aniso, m.aniso_rot, m.emit, m.emit_strength) = (0.3, 0.2, [0.1, 0.0, 0.0], 2.0);
    (m.alpha, m.cutoff, m.cull) = (AlphaMode::Mask, 0.3, true);
    let png = AssetRef {
        file: "tex.png".into(),
        frag: String::new(),
    };
    m.tex.push(Tex {
        slot: TexSlot::Base,
        src: png.clone(),
        uv: 0,
        xf: Some(TexXf {
            offset: [0.1, 0.2],
            rotation: 0.3,
            scale: [2.0, 2.0],
        }),
        wrap: Default::default(),
        filter: Default::default(),
    });
    m.tex.push(Tex {
        slot: TexSlot::Normal,
        src: png.clone(),
        uv: 1,
        xf: None,
        wrap: Default::default(),
        filter: Default::default(),
    });
    m.normal_scale = 0.5;
    m.tex.push(Tex {
        slot: TexSlot::Clearcoat,
        src: png,
        uv: 0,
        xf: None,
        wrap: Default::default(),
        filter: Default::default(),
    });
    m.extras.insert("custom".into(), json!("kept"));
    s.materials.push(m);
    let toonm = s.alloc_id();
    let mut m = Material::new(toonm, "toon_blue");
    m.base = [0.2, 0.3, 0.9, 1.0];
    m.toon = Some(ramp);
    s.materials.push(m);
    let ink = s.alloc_id();
    let mut m = Material::new(ink, "ink");
    (m.base, m.unlit, m.cull) = ([0.0, 0.0, 0.0, 1.0], true, true);
    s.materials.push(m);

    let cube = s.alloc_id();
    s.meshes.push(Mesh {
        id: cube,
        name: "cube".into(),
        src: MeshSrc::Prim(Prim::Cube { size: 1.0 }),
        mats: vec![red],
        targets: vec![],
        extras: Extras::new(),
    });
    let ball = s.alloc_id();
    s.meshes.push(Mesh {
        id: ball,
        name: "ball".into(),
        src: MeshSrc::Prim(Prim::Sphere {
            r: 0.5,
            seg: 16,
            rings: 8,
        }),
        mats: vec![toonm],
        targets: vec![],
        extras: Extras::new(),
    });
    let strip = s.alloc_id();
    let pd = PrimData {
        positions: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
        ],
        normals: vec![[0.0, -1.0, 0.0]; 4],
        uv1: vec![[0.5, 0.5]; 4],
        uv_extra: vec![vec![[0.25, 0.75]; 4], vec![[0.1, 0.2]; 4]],
        uv0: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
        joints: vec![[0, 1, 0, 0]; 4],
        weights: vec![
            [1.0, 0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
        ],
        indices: vec![0, 1, 2, 2, 1, 3],
        targets: vec![MorphData {
            positions: vec![[0.0, 0.0, 0.1]; 4],
            ..Default::default()
        }],
        ..Default::default()
    };
    s.meshes.push(Mesh {
        id: strip,
        name: "strip".into(),
        src: MeshSrc::Inline(Box::new(MeshData { prims: vec![pd] })),
        mats: vec![red],
        targets: vec!["up".into()],
        extras: Extras::from([("by".to_string(), json!("test"))]),
    });

    let one = [1.0; 3];
    let root = add(
        &mut s,
        "root",
        ObjKind::Empty,
        None,
        xf([0.0; 3], [0.0, 0.0, 30.0], one),
    );
    let outline = Outline {
        thickness: 0.03,
        ink: Some(ink),
        ..Default::default()
    };
    let cubeo = add(
        &mut s,
        "Cube",
        ObjKind::Mesh(MeshInst {
            mesh: cube,
            skin: None,
            morph: vec![],
            outline: Some(outline),
        }),
        Some(root),
        xf([1.0, 2.0, 0.5], [10.0, 20.0, 30.0], [1.0, 2.0, 3.0]),
    );
    let ballo = add(
        &mut s,
        "Ball",
        ObjKind::Mesh(MeshInst {
            mesh: ball,
            skin: None,
            morph: vec![],
            outline: None,
        }),
        Some(root),
        xf([-1.0, 0.0, 0.5], [0.0; 3], one),
    );
    s.object_mut(ballo).unwrap().tags = vec!["hero".into(), "toon".into()];
    s.object_mut(ballo)
        .unwrap()
        .extras
        .insert("gltf_custom".into(), json!(7));
    let hidden = add(
        &mut s,
        "Hidden",
        ObjKind::Empty,
        Some(root),
        xf([0.0, 0.0, 3.0], [0.0; 3], one),
    );
    s.object_mut(hidden).unwrap().visible = false;
    let b0 = add(
        &mut s,
        "bone0",
        ObjKind::Empty,
        Some(root),
        xf([0.0, 0.0, 0.0], [0.0; 3], one),
    );
    let b1 = add(
        &mut s,
        "bone1",
        ObjKind::Empty,
        Some(b0),
        xf([0.0, 0.0, 1.0], [0.0, 15.0, 0.0], one),
    );
    let skin = s.alloc_id();
    let stripo = add(
        &mut s,
        "Strip",
        ObjKind::Mesh(MeshInst {
            mesh: strip,
            skin: Some(skin),
            morph: vec![0.25],
            outline: None,
        }),
        Some(root),
        xf([0.0; 3], [0.0; 3], one),
    );
    s.skins.push(Skin {
        id: skin,
        name: "rig".into(),
        joints: vec![b0, b1],
        root: Some(b0),
        ibm: Ibm::Rest,
    });

    let dof = Dof {
        fstop: 1.8,
        focus: 3.0,
        focus_obj: Some(ballo),
        blades: 6,
        rotation: 0.1,
        ratio: 1.2,
    };
    let cam = Camera {
        lens: 35.0,
        fit: SensorFit::Horizontal,
        clip: [0.05, 200.0],
        clip_set: true,
        dof: Some(dof),
        ..Default::default()
    };
    let camo = add(
        &mut s,
        "Cam",
        ObjKind::Camera(cam),
        None,
        xf([0.0, -5.0, 1.0], [80.0, 0.0, 5.0], one),
    );
    add(
        &mut s,
        "CamChild",
        ObjKind::Empty,
        Some(camo),
        xf([0.0, 0.0, -1.0], [0.0, 10.0, 0.0], one),
    );
    let ortho = Camera {
        proj: Proj::Ortho,
        ortho_scale: 8.0,
        ..Default::default()
    };
    let orthoo = add(
        &mut s,
        "Top",
        ObjKind::Camera(ortho),
        None,
        xf([0.0, 0.0, 10.0], [0.0; 3], one),
    );

    let mut sun = Light::new(LightKind::Sun);
    (sun.power, sun.angle, sun.color) = (3.0 * LUX_PER_W_M2, 0.02, [1.0, 0.9, 0.8]);
    add(
        &mut s,
        "Sun",
        ObjKind::Light(sun),
        None,
        xf([0.0; 3], [-50.0, 0.0, 30.0], one),
    );
    let mut point = Light::new(LightKind::Point);
    (point.power, point.radius, point.range) = (500.0, 0.1, Some(20.0));
    let pointo = add(
        &mut s,
        "Bulb",
        ObjKind::Light(point),
        Some(root),
        xf([0.0, 1.0, 2.0], [0.0; 3], one),
    );
    let mut spot = Light::new(LightKind::Spot);
    (spot.power, spot.cone, spot.blend, spot.shadow) = (800.0, 1.0, 0.3, false);
    add(
        &mut s,
        "Spot",
        ObjKind::Light(spot),
        None,
        xf([2.0, -2.0, 3.0], [45.0, 0.0, 45.0], one),
    );
    let mut area = Light::new(LightKind::Area);
    (area.power, area.shape, area.size, area.spread) =
        (300.0, AreaShape::Rectangle, [2.0, 1.0], 1.5);
    let areao = add(
        &mut s,
        "Panel",
        ObjKind::Light(area),
        None,
        xf([-3.0, -1.0, 2.5], [60.0, 0.0, -45.0], one),
    );

    let clip = s.alloc_id();
    let q = |e: [f64; 3]| math::euler_to_quat(e.map(f64::to_radians)).map(|x| x as f32);
    let (q0, q1) = (q([0.0, 15.0, 0.0]), q([0.0, 45.0, 0.0]));
    let mut cubic = vec![0.0; 4];
    cubic.extend(q0);
    cubic.extend([0.0; 4]);
    cubic.extend([0.0; 4]);
    cubic.extend(q1);
    cubic.extend([0.0; 4]);
    s.clips.push(Clip {
        id: clip,
        name: "act".into(),
        src: None,
        bind: vec![],
        tracks: vec![
            track(
                root,
                Prop::Pos,
                Interp::Linear,
                &[0.0, 23.0],
                &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            ),
            track(b1, Prop::Quat, Interp::Cubic, &[0.0, 23.0], &cubic),
            track(
                cubeo,
                Prop::Scale,
                Interp::Step,
                &[0.0, 12.0],
                &[1.0, 2.0, 3.0, 2.0, 2.0, 2.0],
            ),
            track(
                stripo,
                Prop::Morph,
                Interp::Linear,
                &[0.0, 23.0],
                &[0.0, 1.0],
            ),
            track(
                areao,
                Prop::Pos,
                Interp::Linear,
                &[0.0, 23.0],
                &[-3.0, -1.0, 2.5, -2.0, -1.0, 2.5],
            ),
            track(camo, Prop::Focus, Interp::Linear, &[0.0, 23.0], &[3.0, 4.0]),
            track(
                pointo,
                Prop::Power,
                Interp::Step,
                &[0.0, 10.0],
                &[500.0, 100.0],
            ),
        ],
        extras: Extras::new(),
    });
    for (name, a, b, c) in [("A", 0, 11, camo), ("B", 12, 23, orthoo)] {
        let id = s.alloc_id();
        s.timeline.shots.push(Shot {
            id,
            name: name.into(),
            start: a,
            end: b,
            camera: Some(c),
            ext: None,
            extras: Extras::new(),
        });
    }
    let la = s.alloc_id();
    let mut l = LineArt::new(la, "Lines");
    (l.color, l.radius, l.edges) = (
        [0.1, 0.1, 0.1, 1.0],
        0.004,
        vec!["contour".into(), "crease".into()],
    );
    l.material = "lineart_black".into();
    l.extras.insert("use_fuzzy_all".into(), json!(true));
    s.lineart.push(l);
    s.canonical_ids();
    // Phase 1 IR fields: object src + joint pose, light soft falloff, camera sensor height,
    // material vertex colour + clearcoat normal scale, texture wrap/filter (glTF samplers)
    s.objects[1].src = Some(AssetRef::parse("asset.glb#Cube"));
    s.objects[1].pose = Some(Transform {
        pos: [0.0, 0.1, 0.0],
        rot: [0.2, 0.0, 0.0],
        scale: [1.0; 3],
    });
    for o in s.objects.iter_mut() {
        match &mut o.kind {
            ObjKind::Light(l) => l.soft_falloff = false,
            ObjKind::Camera(c) => c.sensor_height = 20.25,
            _ => {}
        }
    }
    let m = &mut s.materials[0];
    m.vertex_color = true;
    m.clearcoat_normal_scale = 0.75;
    m.vary = 0.5;
    m.tex[0].wrap = Wrap::Clamp;
    m.tex[0].filter = Filter::Nearest;
    m.tex[1].wrap = Wrap::Mirror;
    let cc = Tex {
        slot: TexSlot::ClearcoatNormal,
        wrap: Wrap::Clamp,
        ..m.tex[2].clone()
    };
    m.tex.push(cc);
    s
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-5 * (1.0 + a.abs().max(b.abs()))
}

fn same_xf(a: &Transform, b: &Transform) -> bool {
    let (qa, qb) = (
        math::euler_to_quat(a.rot.map(|x| x as f64)),
        math::euler_to_quat(b.rot.map(|x| x as f64)),
    );
    let d: f64 = (0..4).map(|i| qa[i] * qb[i]).sum();
    (0..3).all(|i| close(a.pos[i], b.pos[i]) && close(a.scale[i], b.scale[i]))
        && d.abs() > 1.0 - 1e-9
}

fn tracks_close(a: &[Track], b: &[Track], sa: &Scene, sb: &Scene) {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        let n = |s: &Scene, id| s.object(id).unwrap().name.clone();
        assert_eq!(
            (n(sa, x.target), x.prop, x.interp),
            (n(sb, y.target), y.prop, y.interp)
        );
        assert!(x.times.iter().zip(&y.times).all(|(p, q)| close(*p, *q)));
        assert!(
            x.values.iter().zip(&y.values).all(|(p, q)| close(*p, *q)),
            "{:?}: {:?} vs {:?}",
            x.prop,
            x.values,
            y.values
        );
    }
}

#[test]
fn synthetic_scene_roundtrips_through_glb() {
    let s = synth();
    assert!(s.validate().is_empty(), "{:?}", s.validate());
    let d = tmp("synth");
    std::fs::write(d.join("tex.png"), b"\x89PNG fake bytes").unwrap();
    let mut assets = Assets::new(&d);
    let out = kiln_io::export::export_glb(&s, &mut assets, &d.join("scene.glb")).unwrap();
    assert!(out.dropped.is_empty(), "{:?}", out.dropped);
    let ex: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
    assert_eq!(ex["camera"]["name"], "Cam");
    assert_eq!(ex["area_lights"][0]["animated"], json!(["location"]));
    let opts = kiln_io::import::ImportOpts {
        asset_ref: "scene.glb".into(),
        extras: Some(ex),
        base: Some(d.clone()),
        name: None,
    };
    let r = kiln_io::import::import_gltf(&d.join("scene.glb"), &opts).unwrap();
    let t = r.scene;

    // objects, lights, cameras
    let names = |s: &Scene| s.objects.iter().map(|o| o.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&s), names(&t));
    for (a, b) in s.objects.iter().zip(&t.objects) {
        assert!(
            same_xf(&a.xf, &b.xf),
            "{}: {:?} vs {:?}",
            a.name,
            a.xf,
            b.xf
        );
        assert_eq!(
            (a.visible, &a.tags, &a.extras, &a.src, &a.pose),
            (b.visible, &b.tags, &b.extras, &b.src, &b.pose),
            "{}",
            a.name
        );
        let pn = |s: &Scene, o: &Object| o.parent.map(|p| s.object(p).unwrap().name.clone());
        assert_eq!(pn(&s, a), pn(&t, b));
        match (&a.kind, &b.kind) {
            (ObjKind::Light(x), ObjKind::Light(y)) => assert_eq!(x, y, "{}", a.name),
            (ObjKind::Camera(x), ObjKind::Camera(y)) => {
                let fo = |s: &Scene, c: &Camera| {
                    c.dof
                        .as_ref()
                        .and_then(|d| d.focus_obj)
                        .map(|i| s.object(i).unwrap().name.clone())
                };
                assert_eq!(fo(&s, x), fo(&t, y));
                let strip = |c: &Camera| Camera {
                    dof: c.dof.clone().map(|d| Dof {
                        focus_obj: None,
                        ..d
                    }),
                    ..c.clone()
                };
                assert_eq!(strip(x), strip(y), "{}", a.name);
            }
            (ObjKind::Mesh(x), ObjKind::Mesh(y)) => {
                assert_eq!(s.mesh(x.mesh).unwrap().name, t.mesh(y.mesh).unwrap().name);
                assert_eq!(x.morph, y.morph);
                assert_eq!(x.skin.is_some(), y.skin.is_some());
                assert_eq!(
                    x.outline.as_ref().map(|o| o.thickness),
                    y.outline.as_ref().map(|o| o.thickness)
                );
            }
            (ObjKind::Empty, ObjKind::Empty) => {}
            _ => panic!("{}: kind changed", a.name),
        }
    }
    // materials: every scalar field exact, textures by slot/uv/transform
    for (a, b) in s.materials.iter().zip(&t.materials) {
        let strip = |m: &Material| Material {
            id: Id(0),
            toon: None,
            tex: vec![],
            ..m.clone()
        };
        assert_eq!(strip(a), strip(b));
        assert_eq!(a.toon.is_some(), b.toon.is_some());
        let tx = |m: &Material| {
            m.tex
                .iter()
                .map(|t| (t.slot, t.uv, t.xf, t.wrap, t.filter))
                .collect::<Vec<_>>()
        };
        assert_eq!(tx(a), tx(b));
    }
    assert_eq!(t.ramps[0].stops, s.ramps[0].stops);
    // meshes: prims restored, inline data matches the exported reference
    assert_eq!(t.meshes[0].src, s.meshes[0].src);
    assert_eq!(t.meshes[1].src, s.meshes[1].src);
    assert_eq!(
        (t.meshes[2].targets.clone(), t.meshes[2].extras.clone()),
        (s.meshes[2].targets.clone(), s.meshes[2].extras.clone())
    );
    let mut ta = Assets::new(&d);
    let MeshSrc::Ref(r2) = &t.meshes[2].src else {
        panic!("inline mesh should come back as a ref")
    };
    let m2 = kiln_io::load::mesh_data(&mut ta, r2).unwrap();
    let MeshSrc::Inline(m1) = &s.meshes[2].src else {
        unreachable!()
    };
    assert_eq!(m2.prims[0].positions, m1.prims[0].positions);
    assert_eq!(
        (m2.prims[0].joints.clone(), m2.prims[0].indices.clone()),
        (m1.prims[0].joints.clone(), m1.prims[0].indices.clone())
    );
    assert_eq!(
        m2.prims[0].targets[0].positions,
        m1.prims[0].targets[0].positions
    );
    assert_eq!(
        (&m2.prims[0].uv1, &m2.prims[0].uv_extra),
        (&m1.prims[0].uv1, &m1.prims[0].uv_extra)
    );
    // skin: Rest binds come back as stored matrices
    let i1 = kiln_io::load::skin_ibm(&s, &s.skins[0], &mut ta).unwrap();
    let i2 = kiln_io::load::skin_ibm(&t, &t.skins[0], &mut ta).unwrap();
    assert!(i1
        .iter()
        .flatten()
        .flatten()
        .zip(i2.iter().flatten().flatten())
        .all(|(a, b)| (a - b).abs() < 1e-5));
    // clips: glTF channels + kiln.tracks
    assert_eq!(t.clips.len(), 1);
    let (tr2, skipped) = kiln_io::load::clip_tracks(&t, &t.clips[0], &mut ta).unwrap();
    assert_eq!(skipped, 0);
    tracks_close(&s.clips[0].tracks, &tr2, &s, &t);
    // timeline, render, world, line art, scene extras
    let shot = |s: &Scene| {
        s.timeline
            .shots
            .iter()
            .map(|x| {
                (
                    x.name.clone(),
                    x.start,
                    x.end,
                    s.object(x.camera.unwrap()).unwrap().name.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(shot(&s), shot(&t));
    assert_eq!(
        (t.timeline.fps, t.timeline.start, t.timeline.end),
        (24.0, 0, 23)
    );
    assert_eq!(t.render, s.render);
    assert_eq!(t.world, s.world);
    assert_eq!(t.lineart[0].extras, s.lineart[0].extras);
    assert_eq!(
        LineArt {
            id: Id(0),
            ..t.lineart[0].clone()
        },
        LineArt {
            id: Id(0),
            ..s.lineart[0].clone()
        }
    );
    assert_eq!(t.extras, s.extras);

    // the re-imported scene is valid .kiln text and round-trips exactly
    let text = kiln_lang::print(&t);
    let back = kiln_lang::parse(&text).unwrap();
    assert!(back == t);
    let g = kiln_lang::Grammar::parse(kiln_lang::GRAMMAR).unwrap();
    assert!(
        g.matches("root", &text),
        "{:?}",
        g.first_bad_line("stmt", &text[7..])
    );
}

#[test]
fn cubic_euler_rotation_eases_like_blender() {
    // reel room camera: `track keys Camera.rot cubic 0:0,0,0/83,0,24/0,0,0 149:0,0,0/83,0,-22/0,0,0`;
    // Blender (Bezier, flat end handles) has yaw 15.83 deg at f40 (linear keys gave 11.65)
    let mut s = Scene::new("ease");
    let p = add(
        &mut s,
        "P",
        ObjKind::Empty,
        None,
        xf([0.0; 3], [0.0; 3], [1.0; 3]),
    );
    let r = |d: f32| d.to_radians();
    let mut v = vec![0.0; 3];
    v.extend([r(83.0), 0.0, r(24.0)]);
    v.extend([0.0; 6]);
    v.extend([r(83.0), 0.0, r(-22.0)]);
    v.extend([0.0; 3]);
    let clip = s.alloc_id();
    let tr = track(p, Prop::Rot, Interp::Cubic, &[0.0, 149.0], &v);
    s.clips.push(Clip {
        id: clip,
        name: "ease".into(),
        src: None,
        bind: vec![],
        tracks: vec![tr],
        extras: Extras::new(),
    });
    s.canonical_ids();
    let d = tmp("ease");
    kiln_io::export::export_glb(&s, &mut Assets::new(&d), &d.join("scene.glb")).unwrap();
    let opts = kiln_io::import::ImportOpts {
        asset_ref: "scene.glb".into(),
        ..Default::default()
    };
    let t = kiln_io::import::import_gltf(&d.join("scene.glb"), &opts)
        .unwrap()
        .scene;
    let (tracks, _) = kiln_io::load::clip_tracks(&t, &t.clips[0], &mut Assets::new(&d)).unwrap();
    let q = &tracks[0];
    let k = q
        .times
        .iter()
        .position(|f| (f - 40.0).abs() < 1e-3)
        .expect("a key at f40");
    let got: Vec<f64> = q.values[k * 4..k * 4 + 4]
        .iter()
        .map(|x| *x as f64)
        .collect();
    let want = kiln_ir::math::euler_to_quat([83f64.to_radians(), 0.0, 15.8347f64.to_radians()]);
    let dot: f64 = (0..4).map(|i| got[i] * want[i]).sum::<f64>().abs().min(1.0);
    let err_deg = 2.0 * dot.acos().to_degrees();
    assert!(
        err_deg < 0.05,
        "f40 rotation off Blender's by {err_deg} deg"
    );
}

#[test]
fn euler_spin_survives_export() {
    let mut s = Scene::new("spin");
    let p = add(
        &mut s,
        "P",
        ObjKind::Empty,
        None,
        xf([0.0; 3], [0.0; 3], [1.0; 3]),
    );
    let clip = s.alloc_id();
    let tau = std::f32::consts::TAU;
    let tr = track(
        p,
        Prop::Rot,
        Interp::Linear,
        &[0.0, 48.0],
        &[0.0, 0.0, 0.0, 0.0, 0.0, tau],
    );
    s.clips.push(Clip {
        id: clip,
        name: "spin".into(),
        src: None,
        bind: vec![],
        tracks: vec![tr],
        extras: Extras::new(),
    });
    s.canonical_ids();
    let d = tmp("spin");
    kiln_io::export::export_glb(&s, &mut Assets::new(&d), &d.join("scene.glb")).unwrap();
    let opts = kiln_io::import::ImportOpts {
        asset_ref: "scene.glb".into(),
        ..Default::default()
    };
    let t = kiln_io::import::import_gltf(&d.join("scene.glb"), &opts)
        .unwrap()
        .scene;
    let (tracks, _) = kiln_io::load::clip_tracks(&t, &t.clips[0], &mut Assets::new(&d)).unwrap();
    let q = &tracks[0];
    assert_eq!((q.prop, q.times.len()), (Prop::Quat, 13));
    assert!((q.times[6] - 24.0).abs() < 1e-4);
    let mid = &q.values[24..28];
    assert!(
        mid[2].abs() > 0.9999 && mid[3].abs() < 1e-4,
        "half turn about Z: {mid:?}"
    );
}

/// Per-object material overrides export as mesh copies (glTF binds materials per mesh).
#[test]
fn material_overrides_export_as_mesh_copies() {
    let s = kiln_lang::parse(
        "kiln 1\nscene o\nmat a base=1,0,0\nmat b base=0,0,1\nmesh m cube mat=a\nobj A mesh=m\nobj B mesh=m pos=2,0,0 mat=b\nobj C mesh=m pos=4,0,0 mat=b\n",
    )
    .unwrap();
    let out = kiln_io::export::export(&s, &mut kiln_io::glb::Assets::new(".")).unwrap();
    let doc = kiln_io::glb::parse_json(kiln_io::glb::split(&out.glb).unwrap().0).unwrap();
    // A keeps m; B and C share one copy with material b
    assert_eq!(doc.meshes().count(), 2);
    let none = kiln_io::export::export(
        &kiln_lang::parse(
            "kiln 1\nscene o\nmat a\nmesh m cube mat=a\nobj A mesh=m\nobj B mesh=m\n",
        )
        .unwrap(),
        &mut kiln_io::glb::Assets::new("."),
    )
    .unwrap();
    let doc = kiln_io::glb::parse_json(kiln_io::glb::split(&none.glb).unwrap().0).unwrap();
    assert_eq!(doc.meshes().count(), 1);
}

/// Blender's sensor fit reaches the glTF camera (`BKE_camera_params_compute_viewplane`): a 9:16 short with
/// `fit=vertical sensor_height=24` came out ~1.5x too wide (36 mm across the height), the shorts' biggest loss.
#[test]
fn camera_sensor_fit_exports_blender_fov() {
    let fov = |cam: &str, res: &str| -> (f32, Option<[f32; 2]>) {
        let s = kiln_lang::parse(&format!("kiln 1\nscene c\nrender res={res}\n{cam}\n")).unwrap();
        let out = kiln_io::export::export(&s, &mut Assets::new(".")).unwrap();
        let doc = kiln_io::glb::parse_json(kiln_io::glb::split(&out.glb).unwrap().0).unwrap();
        match doc.cameras().next().unwrap().projection() {
            gltf::camera::Projection::Perspective(p) => (p.yfov(), None),
            gltf::camera::Projection::Orthographic(o) => (0.0, Some([o.xmag(), o.ymag()])),
        }
    };
    let close = |a: f32, b: f32| (a - b).abs() < 1e-5;
    // Portrait: Auto fits the 36 mm sensor to the height, Vertical the sensor_height, Horizontal the width.
    assert!(close(
        fov("cam C lens=50", "1080x1920").0,
        2.0 * (18.0f32 / 50.0).atan()
    ));
    assert!(close(
        fov("cam C lens=50 fit=vertical sensor_height=24", "1080x1920").0,
        2.0 * (12.0f32 / 50.0).atan()
    ));
    let h = fov("cam C lens=50 fit=horizontal", "1080x1920").0;
    assert!(close((h / 2.0).tan(), 18.0 / 50.0 * 1920.0 / 1080.0));
    // Landscape: Auto and Horizontal fit the width; Vertical fits sensor_height to the height.
    assert!(close(
        (fov("cam C lens=50", "1920x1080").0 / 2.0).tan(),
        18.0 / 50.0 * 1080.0 / 1920.0
    ));
    assert!(close(
        fov("cam C lens=50 fit=vertical sensor_height=24", "1920x1080").0,
        2.0 * (12.0f32 / 50.0).atan()
    ));
    // Orthographic: ortho_scale spans the fitted side.
    assert_eq!(
        fov("cam C ortho=6", "1920x1080").1,
        Some([3.0, 3.0 * 1080.0 / 1920.0])
    );
    assert_eq!(
        fov("cam C ortho=6 fit=vertical", "1920x1080").1,
        Some([3.0 * 1920.0 / 1080.0, 3.0])
    );
}

/// A world imported from Blender's extras (no `kiln` round-trip section) keeps Blender's look: `world reflect=0`, so
/// the IR's automatic glossy-only gradient for dark worlds with polished metal (`Scene::reflect`) stays off; a Kiln
/// round trip keeps the automatic rule.
#[test]
fn blender_world_import_has_no_reflect_gradient() {
    let s = kiln_lang::parse(
        "kiln 1\nscene r\nworld color=0.012,0.015,0.035\nmat chrome base=0.9,0.9,0.95 metal=1 rough=0.2\nmesh Box cube size=1 mat=chrome\nobj Box mesh=Box\n",
    )
    .unwrap();
    assert_eq!(
        s.reflect(),
        1.0,
        "a dark world with polished metal gets the gradient"
    );
    let d = tmp("reflect");
    let mut assets = Assets::new(&d);
    kiln_io::export::export_glb(&s, &mut assets, &d.join("scene.glb")).unwrap();
    let ex: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
    let import = |ex: serde_json::Value| {
        let opts = kiln_io::import::ImportOpts {
            asset_ref: "scene.glb".into(),
            extras: Some(ex),
            base: Some(d.clone()),
            name: None,
        };
        kiln_io::import::import_gltf(&d.join("scene.glb"), &opts)
            .unwrap()
            .scene
    };
    let kiln = import(ex.clone());
    assert_eq!(
        (kiln.world.reflect, kiln.reflect()),
        (None, 1.0),
        "Kiln round trip"
    );
    let mut blender = ex;
    blender.as_object_mut().unwrap().remove("kiln");
    let b = import(blender);
    assert_eq!(
        (b.world.reflect, b.reflect()),
        (Some(0.0), 0.0),
        "Blender world"
    );
    assert!(
        kiln_lang::print(&b).contains("reflect=0"),
        "the .kiln shows it"
    );
}

/// Glass is traced unless the scene says no (`Scene::traces_glass`): the round trip keeps both, and Blender's own `false`
/// is a no.
#[test]
fn traced_glass_survives_the_glb_round_trip() {
    let trip = |render: &str, blender: bool| {
        let t = format!("kiln 1\nscene r\n{render}\nmat glass transmission=1 rough=0\nmesh Box cube size=1 mat=glass\nobj Box mesh=Box\n");
        let s = kiln_lang::parse(&t).unwrap();
        let d = tmp("glass");
        kiln_io::export::export_glb(&s, &mut Assets::new(&d), &d.join("scene.glb")).unwrap();
        let mut ex: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
        if blender {
            ex["render"]["eevee"]["use_raytracing"] = json!(false);
        }
        let opts = kiln_io::import::ImportOpts { asset_ref: "scene.glb".into(), extras: Some(ex), base: Some(d.clone()), name: None };
        let b = kiln_io::import::import_gltf(&d.join("scene.glb"), &opts).unwrap().scene;
        (b.traces_glass(), b.render.extras.get("eevee").cloned())
    };
    let says = |on: bool| Some(json!({"use_raytracing": on}));
    assert_eq!(trip("", false), (true, None));
    assert_eq!(trip("render x={\"eevee\":{\"use_raytracing\":false}}", false), (false, says(false)));
    assert_eq!(trip("render x={\"eevee\":{\"use_raytracing\":true}}", false), (false, says(true)));
    assert_eq!(trip("", true), (false, says(false)));
}

#[test]
fn world_fog_and_bevel_survive_the_glb_round_trip() {
    let s = kiln_lang::parse(
        "kiln 1\nscene r\nworld fog=0.04 fog_color=0.9,0.95,1 fog_aniso=0.6 fog_min=-3,-3,0 fog_max=3,3,2.5\nmat edge bevel=0.003 transmission=1 shadow=clear\nmat plain\nmesh Box cube size=1 mat=edge\nobj Box mesh=Box\n",
    )
    .unwrap();
    let d = tmp("fogbevel");
    let mut assets = Assets::new(&d);
    kiln_io::export::export_glb(&s, &mut assets, &d.join("scene.glb")).unwrap();
    let ex: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
    assert_eq!(
        ex["world"]["fog"]["density"].as_f64().map(|v| v as f32),
        Some(0.04)
    );
    assert_eq!(
        ex["kiln"]["ir"]["mat"]["edge"]["bevel"]
            .as_f64()
            .map(|v| v as f32),
        Some(0.003)
    );
    let opts = kiln_io::import::ImportOpts {
        asset_ref: "scene.glb".into(),
        extras: Some(ex),
        base: Some(d.clone()),
        name: None,
    };
    let b = kiln_io::import::import_gltf(&d.join("scene.glb"), &opts)
        .unwrap()
        .scene;
    assert_eq!(b.world.fog, s.world.fog);
    let bevel = |n: &str| b.materials.iter().find(|m| m.name == n).map(|m| m.bevel);
    assert_eq!((bevel("edge"), bevel("plain")), (Some(0.003), Some(0.0)));
    let clear = |n: &str| b.materials.iter().find(|m| m.name == n).map(|m| m.clear_shadow);
    assert_eq!((clear("edge"), clear("plain")), (Some(true), Some(false)));
}

/// The file has the colour of a warm lamp in one number; ours comes back as it was written, and so do its keys.
#[test]
fn a_warm_lamp_survives_the_glb_round_trip() {
    let text = "kiln 1\nscene r\ntimeline fps=10 frames=0..10\nlight Lamp area power=50 size=1 temp=2700 color=1,0.5,0.25\n\
        light Bulb point power=50 temp=4000\nlight Plain point power=50 color=1,0.5,0.25\nclip c\ntrack c Lamp.color linear 0:1,0.5,0.25 10:0,1,0\n";
    let s = kiln_lang::parse(text).unwrap();
    let d = tmp("warm");
    kiln_io::export::export_glb(&s, &mut Assets::new(&d), &d.join("scene.glb")).unwrap();
    let ex = serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
    let opts = kiln_io::import::ImportOpts { asset_ref: "scene.glb".into(), extras: Some(ex), base: Some(d.clone()), name: None };
    let b = kiln_io::import::import_gltf(&d.join("scene.glb"), &opts).unwrap().scene;
    let lamp = |s: &Scene, n: &str| match &s.objects.iter().find(|o| o.name == n).unwrap().kind {
        ObjKind::Light(l) => (l.temp, l.color),
        _ => panic!("{n} is no lamp"),
    };
    for n in ["Lamp", "Bulb", "Plain"] {
        assert_eq!(lamp(&b, n), lamp(&s, n), "{n}");
    }
    let keys = |s: &Scene| s.clips.iter().flat_map(|c| &c.tracks).find(|t| t.prop == Prop::Color).unwrap().values.clone();
    for (x, y) in keys(&b).iter().zip(keys(&s)) {
        assert!(close(*x, y), "{:?}", keys(&b));
    }
}

#[test]
fn toon_rim_survives_the_glb_round_trip() {
    let s = kiln_lang::parse(
        "kiln 1\nscene r\nramp toon constant 0:0.3,0.3,0.3 0.5:1,1,1\nmat red base=1,0,0 toon=toon rim=0.25\nmat plain base=0.5,0.5,0.5\nmesh Box cube size=1 mat=red\nobj Box mesh=Box\n",
    )
    .unwrap();
    assert_eq!(s.materials[0].rim, 0.25);
    let d = tmp("rim");
    let mut assets = Assets::new(&d);
    kiln_io::export::export_glb(&s, &mut assets, &d.join("scene.glb")).unwrap();
    let ex: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
    assert_eq!(
        ex["kiln"]["ir"]["mat"]["red"]["rim"],
        serde_json::json!(0.25)
    );
    let opts = kiln_io::import::ImportOpts {
        asset_ref: "scene.glb".into(),
        extras: Some(ex),
        base: Some(d.clone()),
        name: None,
    };
    let b = kiln_io::import::import_gltf(&d.join("scene.glb"), &opts)
        .unwrap()
        .scene;
    let rim = |n: &str| b.materials.iter().find(|m| m.name == n).map(|m| m.rim);
    assert_eq!((rim("red"), rim("plain")), (Some(0.25), Some(0.0)));
}

#[test]
fn exporting_a_material_graph_says_what_is_lost() {
    let mut s = synth();
    s.materials[0].graph = Some(Box::new(MatGraph { src: "rough = 0.5".into(), nodes: vec![], outs: vec![("rough".into(), MatArg::F(0.5))] }));
    let name = s.materials[0].name.clone();
    let d = tmp("graph");
    std::fs::write(d.join("tex.png"), b"\x89PNG fake bytes").unwrap();
    let mut assets = Assets::new(&d);
    let out = kiln_io::export::export_glb(&s, &mut assets, &d.join("scene.glb")).unwrap();
    assert!(out.dropped.iter().any(|d| d.contains("material graph") && d.contains(&name)), "{:?}", out.dropped);
}

#[test]
fn translucency_survives_plain_gltf() {
    let s = kiln_lang::parse(
        "kiln 1\nscene r\nmat leaf base=0.2,0.5,0.1 translucency=0.5\nmat lamp base=1,1,1 translucency=0.4 translucency_color=1,0.8,0.6\nmat plain\nmesh Box cube size=1 mat=leaf\nmesh Cap cube size=1 mat=lamp\nmesh Bit cube size=1 mat=plain\nobj Box mesh=Box\nobj Cap mesh=Cap\nobj Bit mesh=Bit\n",
    )
    .unwrap();
    let d = tmp("translucency");
    let mut assets = Assets::new(&d);
    kiln_io::export::export_glb(&s, &mut assets, &d.join("scene.glb")).unwrap();
    // no extras: KHR_materials_diffuse_transmission alone carries it
    let opts = kiln_io::import::ImportOpts {
        asset_ref: "scene.glb".into(),
        extras: None,
        base: Some(d.clone()),
        name: None,
    };
    let b = kiln_io::import::import_gltf(&d.join("scene.glb"), &opts)
        .unwrap()
        .scene;
    let get = |n: &str| {
        let m = b.materials.iter().find(|m| m.name == n).unwrap();
        (m.translucency, m.translucency_color)
    };
    assert_eq!(get("leaf"), (0.5, None), "the base colour comes through");
    assert_eq!(get("lamp"), (0.4, Some([1.0, 0.8, 0.6])));
    assert_eq!(get("plain"), (0.0, None));
}

/// `world sky=true` becomes a picture and the light of the sun that asks for it; the scene keeps both keys in a file.
#[test]
fn a_real_sky_is_a_picture_for_every_renderer() {
    let d = tmp("sky");
    let t = "kiln 1\nscene s\nworld sky=true sky_dust=2\nlight Sun sun rot=80,0,-90 strength=2 color=0,1,0 sky=true\n\
             light Fill sun rot=0,0,0 strength=3 color=0,1,0\nmesh b cube size=1\nobj A mesh=b\n";
    let s = kiln_lang::parse(t).unwrap();
    let mut a = Assets::new(&d);
    let low = kiln_io::phys::lowered(&s, &mut a).unwrap();
    let file = low.world.hdri.clone().unwrap();
    assert!(low.world.sky.is_none() && d.join(&file).exists(), "{file}");
    let lamp = |s: &kiln_ir::Scene, n: &str| match &s.objects.iter().find(|o| o.name == n).unwrap().kind {
        kiln_ir::ObjKind::Light(l) => l.clone(),
        _ => panic!(),
    };
    let (sun, fill) = (lamp(&low, "Sun"), lamp(&low, "Fill"));
    // 10 degrees high: orange; as strong as at noon, the picture is scaled by the height of the sun
    assert!(sun.color[0] == 1.0 && sun.color[1] < 0.8 && sun.color[2] < 0.5 * sun.color[1] + 0.1, "{:?}", sun.color);
    let (_, one) = kiln_io::sky::sunlight(&s.world.sky.unwrap(), [80f64.to_radians().sin(), 0.0, 80f64.to_radians().cos()]);
    let lux = 683.0; // of `strength=1`
    assert!((2.0..5.0).contains(&one) && (sun.power / (2.0 * lux) - one).abs() < 0.01 * one, "{} {one}", sun.power);
    assert_eq!((fill.color, fill.power), ([0.0, 1.0, 0.0], 3.0 * lux));
    // the same sky is not computed again, another one gets a file of its own
    assert_eq!(kiln_io::phys::lowered(&s, &mut a).unwrap().world.hdri.as_ref(), Some(&file));
    let other = kiln_lang::parse(&t.replace("sky_dust=2", "sky_dust=1")).unwrap();
    assert_ne!(kiln_io::phys::lowered(&other, &mut a).unwrap().world.hdri, Some(file));

    let path = d.join("scene.glb");
    kiln_io::export::export_glb(&s, &mut a, &path).unwrap();
    let ex = serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
    let opts = kiln_io::import::ImportOpts { asset_ref: "scene.glb".into(), extras: Some(ex), base: Some(d.clone()), name: None };
    let b = kiln_io::import::import_gltf(&path, &opts).unwrap().scene;
    assert_eq!(b.world.sky, s.world.sky);
    assert!(lamp(&b, "Sun").sky && !lamp(&b, "Fill").sky && b.world.hdri.is_none());
    let (one, two) = (lamp(&b, "Sun"), lamp(&s, "Sun"));
    assert_eq!((one.power, one.color), (two.power, two.color), "the sky takes its part of the light once");
}

/// glTF has no slot for subsurface scattering and fog: they live in `kiln.ir.mat` and `world`, default values stay out.
#[test]
fn subsurface_and_fog_survive_the_glb_round_trip() {
    let t = "kiln 1\nscene r\nmat skin subsurface=1\nmat wax subsurface=0.8 subsurface_radius=0.02,0.012,0.006 subsurface_anisotropy=0.5\n\
             mat mist volume=0.4 volume_color=0.9,0.95,1 volume_aniso=0.5 volume_soft=0.3 volume_noise=0.8 volume_wind=0,0.2,0\nobj M mesh=b mat=mist\n\
             world fog=0.05 fog_height=4 fog_base=0.5 fog_over=C,A fog_noise=0.7 fog_noise_size=3 fog_wind=0.5,0,0 fog_bounces=4\n\
             mat plain rough=0.4\nmesh b cube size=1\nobj A mesh=b mat=skin\nobj B mesh=b mat=wax\nobj C mesh=b mat=plain\n";
    let a = kiln_lang::parse(t).unwrap();
    let d = tmp("sss");
    let path = d.join("scene.glb");
    kiln_io::export::export_glb(&a, &mut Assets::new(&d), &path).unwrap();
    let ex: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
    let opts = kiln_io::import::ImportOpts {
        asset_ref: "scene.glb".into(),
        extras: Some(ex.clone()),
        base: Some(d.clone()),
        name: None,
    };
    let b = kiln_io::import::import_gltf(&path, &opts).unwrap().scene;
    let m = &ex["kiln"]["ir"]["mat"];
    assert_eq!(m["skin"], serde_json::json!({"subsurface": 1.0}));
    assert!(m["wax"]["subsurface_radius"][0].as_f64().is_some_and(|r| (r - 0.02).abs() < 1e-6));
    assert!(m["plain"]["subsurface"].is_null());
    for want in &a.materials {
        let got = b.materials.iter().find(|m| m.name == want.name).unwrap();
        assert_eq!(
            (got.subsurface, got.subsurface_radius, got.subsurface_anisotropy),
            (want.subsurface, want.subsurface_radius, want.subsurface_anisotropy),
            "{}",
            want.name
        );
        assert_eq!(got.volume, want.volume, "{}", want.name);
    }
    assert_eq!((b.world.fog, b.world.fog_bounces), (a.world.fog, a.world.fog_bounces));
    let over = |s: &kiln_ir::Scene| s.world.fog_over.iter().map(|i| s.object(*i).unwrap().name.clone()).collect::<Vec<_>>();
    assert_eq!((over(&b), over(&a)), (vec!["C".into(), "A".into()], vec!["C".into(), "A".into()]));
}

/// glTF has no strands: they live in `kiln.ir.obj`, their material by name.
#[test]
fn strands_survive_the_glb_round_trip() {
    let t = "kiln 1\nscene r\nmat skin\nmat fur base=0.4,0.25,0.12\nmesh b cube size=1 mat=skin\nobj Cat mesh=b\n\
             strands Cat count=300 length=0.03 mat=fur clump=0.6 near=0,0,0.5,0.2\nstrands Cat count=24 blade=true map=\"m.png\"\n";
    let a = kiln_lang::parse(t).unwrap();
    let d = tmp("strands");
    let path = d.join("scene.glb");
    let r = kiln_io::export::export_glb(&a, &mut Assets::new(&d), &path).unwrap();
    assert!(r.dropped.is_empty(), "{:?}", r.dropped);
    let ex = serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
    let opts = kiln_io::import::ImportOpts { asset_ref: "scene.glb".into(), extras: Some(ex), base: Some(d.clone()), name: None };
    let r = kiln_io::import::import_gltf(&path, &opts).unwrap();
    let text = |s: &kiln_ir::Scene| kiln_lang::print(s).lines().filter(|l| l.starts_with("strands")).map(String::from).collect::<Vec<_>>();
    assert_eq!(text(&r.scene), text(&a), "{:?}", r.dropped);
    assert!(text(&a)[0].contains("mat=fur"));
}

/// Sheen, thin film, dispersion and the colour inside glass have glTF extensions of their own, the rest lives in `kiln.ir.mat`.
#[test]
fn layers_survive_the_glb_round_trip_and_other_programs_read_them() {
    let t = "kiln 1\nscene r\nmat silk sheen=0.5 sheen_rough=0.25 sheen_color=1,0.5,0.25\nmat soap metal=1 film=380 film_ior=1.25 film_weight=0.5\n\
             mat prism base=0.5,0.75,1 transmission=1 dispersion=0.5 glass_depth=0.125\nmat paint clearcoat=1 clearcoat_color=1,0.5,0.25 clearcoat_dark=1 diffuse_rough=0.5\n\
             mat plain rough=0.4\nmesh b cube size=1\nobj A mesh=b mat=silk\nobj B mesh=b mat=soap\nobj C mesh=b mat=prism\nobj D mesh=b mat=paint\nobj E mesh=b mat=plain\n";
    let a = kiln_lang::parse(t).unwrap();
    let d = tmp("layers");
    let path = d.join("scene.glb");
    kiln_io::export::export_glb(&a, &mut Assets::new(&d), &path).unwrap();
    let ex: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("extras.json")).unwrap()).unwrap();
    let read = |extras: Option<serde_json::Value>| {
        let opts = kiln_io::import::ImportOpts { asset_ref: "scene.glb".into(), extras, base: Some(d.clone()), name: None };
        kiln_io::import::import_gltf(&path, &opts).unwrap().scene
    };
    let of = |s: &kiln_ir::Scene, n: &str| s.materials.iter().find(|m| m.name == n).unwrap().clone();
    let b = read(Some(ex));
    for want in &a.materials {
        let got = of(&b, &want.name);
        assert_eq!((got.layers, got.base), (want.layers.clone(), want.base), "{}", want.name);
    }
    // without Kiln's own notes, as any other program sees the file
    let c = read(None);
    for n in ["silk", "soap", "prism"] {
        assert_eq!((of(&c, n).layers, of(&c, n).base), (of(&a, n).layers, of(&a, n).base), "{n}");
    }
    assert!(of(&c, "plain").layers.is_none());
}

/// Files from other programs hold a shape key as a short list of the points that move; it loads as the whole one.
#[test]
fn short_lists_of_shape_keys_load_whole() {
    let pos: Vec<[f32; 3]> = (0..9).map(|i| [(i % 3) as f32, 0.0, (i / 3) as f32]).collect();
    let still = vec![[0.0; 3]; 9];
    let mut one = still.clone();
    one[4] = [0.0, 0.5, 0.25];
    let all: Vec<[f32; 3]> = pos.iter().map(|p| [0.0, p[0] + 1.0, 0.0]).collect();
    let keys = [one, still, all];
    let p = kiln_files::Prim { pos, idx: vec![0, 3, 1, 1, 3, 4, 4, 7, 5], targets: keys.to_vec(), ..Default::default() };
    let mesh = kiln_files::Mesh { name: "Sheet".into(), prims: vec![p], targets: ["one", "still", "all"].map(|n| (n.to_string(), 0.0)).to_vec() };
    let node = kiln_files::Node { mesh: Some(0), ..kiln_files::Node::new("Sheet") };
    let glb = kiln_files::Model { nodes: vec![node], meshes: vec![mesh], ..Default::default() }.glb();
    let d = tmp("short_lists");
    std::fs::write(d.join("sheet.glb"), &glb).unwrap();
    let s = kiln_io::import::import_gltf(&d.join("sheet.glb"), &Default::default()).unwrap().scene;
    assert_eq!(s.meshes[0].targets, ["one", "still", "all"]);
    let MeshSrc::Ref(r) = &s.meshes[0].src else { panic!("a file's mesh is a ref") };
    let m = kiln_io::load::mesh_data(&mut Assets::new(&d), r).unwrap();
    for (k, t) in keys.iter().zip(&m.prims[0].targets) {
        let want: Vec<_> = k.iter().map(|v| kiln_io::conv::pos_g2b(*v)).collect();
        assert_eq!(t.positions, want);
    }
}

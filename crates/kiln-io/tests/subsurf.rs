//! `subsurf=` through the scene lowering.
use kiln_ir::{MeshSrc, ObjKind, Scene};

fn low(src: &str) -> (Scene, Vec<kiln_geo::Stat>) {
    let s = kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"));
    let mut load = |m: &kiln_ir::Mesh| match &m.src {
        MeshSrc::Prim(p) => Some(kiln_io::prim::build(p)),
        MeshSrc::Inline(d) => Some((**d).clone()),
        _ => None,
    };
    kiln_geo::lower(&s, &mut load)
}

#[test]
fn objects_share_a_subdivided_mesh() {
    let (s, st) = low("mesh c cube size=1\nobj a mesh=c subsurf=2\nobj b mesh=c subsurf=2 pos=3,0,0\nobj d mesh=c\n");
    let id = |n: &str| {
        let o = s.objects.iter().find(|o| o.name == n).expect("object");
        match &o.kind {
            ObjKind::Mesh(m) => m.mesh,
            _ => panic!("{n} is no mesh"),
        }
    };
    assert!(id("a") == id("b") && id("a") != id("d"));
    assert_eq!(
        (st.len(), st[0].levels, st[0].faces, st[0].verts),
        (2, 2, 96, 146)
    );
    assert!(st.iter().all(|x| x.err.is_none()));
}

#[test]
fn a_graph_instances_the_smooth_mesh_and_its_own_result_is_smoothed() {
    let (s, st) = low(
        "mesh c cube size=1\nmesh p plane size=4\nobj src mesh=c subsurf=1 hide=true\n\
         obj f mesh=p subsurf=1\ngeo f scatter inst=src density=2 seed=1\n",
    );
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    let src = s.objects.iter().find(|o| o.name == "src").expect("src");
    let ObjKind::Mesh(m) = &src.kind else {
        panic!()
    };
    let n = s
        .objects
        .iter()
        .filter(|o| matches!(&o.kind, ObjKind::Mesh(x) if x.mesh == m.mesh))
        .count();
    assert!(n > 3, "{n} objects use the smooth cube");
}

#[test]
fn heights_are_diced_for_the_camera() {
    // a ramp from black to white, sixteen bits
    let dir = std::env::temp_dir().join(format!("kiln-disp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let mut b = vec![];
    {
        let mut e = png::Encoder::new(&mut b, 256, 4);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(png::BitDepth::Sixteen);
        let px: Vec<u8> = (0..1024u32)
            .flat_map(|i| ((i % 256 * 257) as u16).to_be_bytes())
            .collect();
        e.write_header()
            .expect("png")
            .write_image_data(&px)
            .expect("png");
    }
    std::fs::write(dir.join("h.png"), b).expect("write");
    let run = |cam: &str, dice: &str| {
        let s = kiln_lang::parse(&format!(
            "render res=960x540\nmesh p plane size=2\nobj a mesh=p disp=\"h.png\" height=0.5{dice}\ncam c {cam}\n"
        ))
        .unwrap_or_else(|e| panic!("{e:?}"));
        let (s, st) = kiln_io::geo::lowered(&s, &mut kiln_io::glb::Assets::new(&dir));
        assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
        let m = s.meshes.last().expect("mesh");
        let MeshSrc::Inline(d) = &m.src else { panic!() };
        ((**d).clone(), st[0].faces)
    };
    let (d, near) = run("pos=0,0,4 lens=35", "");
    for (p, n) in d.prims[0].positions.iter().zip(&d.prims[0].normals) {
        // away from the ends, where the picture repeats
        if p[0].abs() < 0.98 {
            assert!((p[2] - (0.25 + p[0] * 0.25)).abs() < 2e-3, "{p:?}");
        }
        if p[0].abs() < 0.9 {
            assert!((n[0] + 0.2425).abs() < 0.01 && n[2] > 0.96, "{n:?}");
        }
    }
    let (_, far) = run("pos=0,0,16 lens=35", "");
    let (_, fine) = run("pos=0,0,4 lens=35", " dice=2");
    assert!(near > far * 8 && near < far * 32, "{near} {far}");
    assert!(fine > near * 3 && fine < near * 6, "{fine} {near}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn displacement_opens_no_crack() {
    // a cube's faces have their own vertices, normals and UVs; the camera is close to one corner
    let s = kiln_lang::parse("mesh c cube size=1\nobj a mesh=c\n").expect("scene");
    let kiln_ir::MeshSrc::Prim(p) = &s.meshes[0].src else {
        panic!()
    };
    let d = kiln_io::prim::build(p);
    let eye = kiln_geo::displace::Eye {
        pos: [0.7, 0.7, 0.7],
        px: 900.0,
        ..Default::default()
    };
    let dice = kiln_geo::displace::Dice {
        px: 12.0,
        max: 1_000_000,
        relief: None,
    };
    let one = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let h = |p: &kiln_geo::displace::Point| (p.uv[0] * 20.0).sin() * (p.uv[1] * 17.0).cos() * 0.05;
    let m = kiln_geo::displace::mesh(&d, &one, &[eye], dice, &h);
    let p = &m.prims[0];
    let key = |i: u32| p.positions[i as usize].map(|x| (x * 1e5).round() as i32);
    let mut edges = std::collections::HashMap::new();
    for t in p.indices.as_chunks::<3>().0 {
        for k in 0..3 {
            let (a, b) = (key(t[k]), key(t[(k + 1) % 3]));
            *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }
    assert!(p.indices.len() > 3000);
    assert!(
        edges.values().all(|n| *n == 2),
        "every edge has two triangles"
    );
}

#[test]
fn a_materials_bump_becomes_relief() {
    let dir = std::env::temp_dir().join(format!("kiln-dispbump-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let mut b = vec![];
    {
        // left half black, right half white
        let mut e = png::Encoder::new(&mut b, 64, 2);
        e.set_color(png::ColorType::Grayscale);
        let px: Vec<u8> = (0..128)
            .map(|i| if i % 64 < 32 { 0 } else { 255 })
            .collect();
        let mut w = e.write_header().expect("png");
        w.write_image_data(&px).expect("png");
    }
    std::fs::write(dir.join("h.png"), b).expect("write");
    let run = |mat: &str, objs: &str| {
        let s = kiln_lang::parse(&format!(
            "render res=960x540\nmat M {{ {mat} }}\nmesh p plane size=2 mat=M\n{objs}cam c pos=0,0,4 lens=35\n"
        ))
        .unwrap_or_else(|e| panic!("{e:?}"));
        kiln_io::geo::lowered(&s, &mut kiln_io::glb::Assets::new(&dir))
    };
    let mesh = |s: &kiln_ir::Scene, i: usize| {
        let kiln_ir::ObjKind::Mesh(m) = &s.objects[i].kind else {
            panic!()
        };
        let m = s.mesh(m.mesh).expect("mesh");
        let MeshSrc::Inline(d) = &m.src else { panic!() };
        ((**d).clone(), m.mats.clone())
    };
    // two objects have the material: the displaced one gets its own, without the bump
    let wave = "base = #a05020; bump = sin(obj.x*3)*0.1";
    let (s, st) = run(wave, "obj a mesh=p disp=bump pos=5,0,0\nobj b mesh=p\n");
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    let (d, mats) = mesh(&s, 0);
    assert!(d.prims[0].positions.len() > 1000);
    for (p, n) in d.prims[0].positions.iter().zip(&d.prims[0].normals) {
        assert!((p[2] - (p[0] * 3.0).sin() * 0.1).abs() < 1e-5, "{p:?}");
        let k = (p[0] * 3.0).cos() * 0.3;
        assert!(
            p[0].abs() > 0.95 || (n[0] / n[2] + k).abs() < 0.01,
            "{p:?} {n:?}"
        );
    }
    let sets = |id| {
        s.material(id)
            .and_then(|m| m.graph.as_ref())
            .map(|g| (g.out("base").is_some(), g.out("bump").is_some()))
    };
    assert_eq!(sets(mats[0]), Some((true, false)));
    let m = s.materials.iter().find(|m| m.name == "M").expect("M");
    assert_eq!(sets(m.id), Some((true, true)));
    // height= is a factor; a picture, and the last user of a material keeps its name
    let (s, st) = run(
        "bump = image(\"h.png\", space=data).x*0.2",
        "obj a mesh=p disp=bump height=0.5\n",
    );
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    let (d, mats) = mesh(&s, 0);
    assert!(s
        .material(mats[0])
        .is_some_and(|m| m.name == "M" && m.graph.is_none()));
    for p in d.prims[0]
        .positions
        .iter()
        .filter(|p| (0.1..0.9).contains(&p[0].abs()))
    {
        let z = if p[0] > 0.0 { 0.1 } else { 0.0 };
        assert!((p[2] - z).abs() < 1e-5, "{p:?}");
    }
    // the numbers on the material's line
    let own = "mat N { bump = rough*metal*0.4 } rough=0.5 metal=0.5\nmesh q plane size=2 mat=N\nobj a mesh=q disp=bump\n";
    let (s, st) = run("base = #fff", own);
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    assert!(mesh(&s, 0).0.prims[0].positions.iter().all(|p| (p[2] - 0.1).abs() < 1e-6));
    for (mat, say) in [
        ("base = #fff", "sets no bump"),
        ("bump = noise(obj, w=time)*0.1", "changes over time"),
    ] {
        let (_, st) = run(mat, "obj a mesh=p disp=bump\n");
        let e = st[0].err.as_ref().expect(say);
        assert!(e.contains(say), "{e}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn relief_lies_where_the_texture_lies() {
    let dir = std::env::temp_dir().join(format!("kiln-dispv-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let mut b = vec![];
    {
        // upper half of the picture white
        let mut e = png::Encoder::new(&mut b, 2, 64);
        e.set_color(png::ColorType::Grayscale);
        let px: Vec<u8> = (0..128).map(|i| if i < 64 { 255 } else { 0 }).collect();
        let mut w = e.write_header().expect("png");
        w.write_image_data(&px).expect("png");
    }
    std::fs::write(dir.join("h.png"), b).expect("write");
    for (mat, disp) in [
        ("rough = 1", "\"h.png\" height=0.2"),
        ("bump = image(\"h.png\", space=data).x*0.2", "bump"),
    ] {
        let s = kiln_lang::parse(&format!(
            "render res=960x540\nmat M {{ {mat} }}\nmesh p plane size=2 mat=M\nobj a mesh=p disp={disp}\ncam c pos=0,0,4\n"
        ))
        .unwrap_or_else(|e| panic!("{e:?}"));
        let (s, st) = kiln_io::geo::lowered(&s, &mut kiln_io::glb::Assets::new(&dir));
        assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
        let MeshSrc::Inline(d) = &s.meshes.last().expect("mesh").src else {
            panic!()
        };
        let p = &d.prims[0];
        for (p, uv) in p.positions.iter().zip(&p.uv0) {
            // glTF: v = 0 is the upper edge of a picture
            if (0.05..0.45).contains(&uv[1]) || (0.55..0.95).contains(&uv[1]) {
                let z = if uv[1] < 0.5 { 0.2 } else { 0.0 };
                assert!((p[2] - z).abs() < 1e-5, "{disp}: {p:?} {uv:?}");
            }
        }
    }
    std::fs::remove_dir_all(&dir).ok();
}

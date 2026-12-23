//! `paint` lines: strokes, splats, dirt and stamps land where their points are, on every kind of mesh.
use kiln_io::glb::Assets;
use kiln_io::geo::lowered;
use kiln_ir::{MatArg, MeshSrc, ObjKind, PrimData, Scene, TexSlot};
use std::path::{Path, PathBuf};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiln-paint-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&d).ok();
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn scene(t: &str) -> Scene {
    kiln_lang::parse(&format!("kiln 1\nscene s\n{t}\n")).unwrap_or_else(|e| panic!("{e:?}"))
}

fn low(t: &str, d: &Path) -> Scene {
    let (s, st) = lowered(&scene(t), &mut Assets::new(d));
    assert!(st.iter().all(|s| s.err.is_none()), "{st:?}");
    assert!(s.validate().is_empty(), "{:?}", s.validate());
    s
}

fn prim(s: &Scene, o: &str) -> PrimData {
    let o = s.objects.iter().find(|x| x.name == o).unwrap();
    let ObjKind::Mesh(m) = &o.kind else { panic!() };
    match &s.mesh(m.mesh).unwrap().src {
        MeshSrc::Inline(d) => d.prims[0].clone(),
        MeshSrc::Prim(p) => kiln_io::prim::build(p).prims[0].clone(),
        MeshSrc::Ref(_) => panic!(),
    }
}

/// The stored colour of a texture at the place of the surface nearest to `p`.
fn at(s: &Scene, d: &Path, o: &str, slot: TexSlot, p: [f32; 3]) -> [u8; 4] {
    let ob = s.objects.iter().find(|x| x.name == o).unwrap();
    let m = s.material(s.obj_mats(ob)[0]).unwrap();
    let t = m.tex.iter().find(|t| t.slot == slot).unwrap_or_else(|| panic!("no {slot:?} on {}", m.name));
    let mut r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(d.join(&t.src.file)).unwrap())).read_info().unwrap();
    let mut px = vec![0; r.output_buffer_size().unwrap()];
    let n = r.next_frame(&mut px).unwrap().width as usize;
    let q = prim(s, o);
    let mut best = (f32::MAX, [0.0; 2]);
    for t in q.indices.as_chunks::<3>().0 {
        for i in 0..=40 {
            for j in 0..=40 - i {
                let w = [i as f32 / 40.0, j as f32 / 40.0, (40 - i - j) as f32 / 40.0];
                let of = |k: usize| (0..3).map(|c| q.positions[t[c] as usize][k] * w[c]).sum::<f32>();
                let l = (0..3).map(|k| (of(k) - p[k]).powi(2)).sum::<f32>();
                if l < best.0 {
                    best = (l, [0, 1].map(|k| (0..3).map(|c| q.uv0[t[c] as usize][k] * w[c]).sum()));
                }
            }
        }
    }
    assert!(best.0 < 0.01, "{p:?} is {} away", best.0.sqrt());
    let [x, y] = best.1.map(|v| ((v * n as f32) as usize).min(n - 1));
    px[(y * n + x) * 4..][..4].try_into().unwrap()
}

const RED: &str = "color=1,0,0 ragged=0 soft=0";

#[test]
fn a_stroke_stays_on_the_side_it_is_put_on() {
    let d = dir("stroke");
    let s = low(&format!("mat Grey base=0.2,0.2,0.2\nmesh c cube mat=Grey\nobj Box mesh=c\npaint a stroke on=Box at=-0.6,-1.2,0.2,0.6,-1.2,0.2 r=0.1 {RED}"), &d);
    let c = |x, y, z| at(&s, &d, "Box", TexSlot::Base, [x, y, z]);
    let (red, grey) = ([255, 0, 0, 255], [124, 124, 124, 255]);
    assert_eq!((c(0.0, -1.0, 0.2), c(-0.6, -1.0, 0.2), c(0.5, -1.0, 0.27)), (red, red, red));
    // beside it, on the side behind and on top there is none
    assert_eq!((c(0.0, -1.0, 0.35), c(0.0, 1.0, 0.2), c(0.0, 0.0, 1.0), c(0.8, -1.0, 0.2)), (grey, grey, grey, grey));
    // the cube had one square for six sides; its own mesh and material stay as they are
    let ObjKind::Mesh(m) = &s.objects[0].kind else { panic!() };
    assert_eq!((s.meshes.len(), s.mesh(m.mesh).unwrap().name.as_str()), (2, "c~Box"));
    assert_eq!(s.materials[0].base, [0.2, 0.2, 0.2, 1.0]);
    assert_eq!(prim(&s, "Box").indices.len(), 36);
}

#[test]
fn a_stroke_runs_around_a_corner() {
    let d = dir("corner");
    let s = low(&format!("mesh c cube\nobj Box mesh=c\npaint a stroke on=Box at=0,-1,0.5,0,-1,1,0,0,1 r=0.12 {RED}"), &d);
    let c = |x, y, z| at(&s, &d, "Box", TexSlot::Base, [x, y, z])[1];
    assert_eq!((c(0.0, -1.0, 0.6), c(0.0, -1.0, 0.95), c(0.0, -0.95, 1.0), c(0.0, -0.3, 1.0)), (0, 0, 0, 0));
    assert!(c(0.0, 0.4, 1.0) > 200 && c(0.3, -0.5, 1.0) > 200);
}

#[test]
fn good_uvs_are_kept_and_points_are_metres() {
    let d = dir("own");
    // twice as large in the scene: the point and the width are metres there, so half of that on the mesh
    let s = low(&format!("mesh b sphere\nobj Ball mesh=b scale=2 rot=0,0,40\npaint a splat on=Ball at=0,-2,0 r=0.4 drops=0 {RED}"), &d);
    assert_eq!(s.meshes.len(), 1);
    let c = |a: f32| at(&s, &d, "Ball", TexSlot::Base, [a.sin(), -a.cos(), 0.0])[1];
    assert_eq!((c(0.0), c(0.17), c(-0.17)), (0, 0, 0));
    assert!(c(0.25) > 200 && c(-0.25) > 200);
}

#[test]
fn paint_covers_gloss_glow_and_glass() {
    let d = dir("cover");
    let s = low(
        &format!("mat M base=0.9,0.9,0.9 metal=1 rough=0.05 emit=1,1,1 emit_strength=2 transmission=0.5 clearcoat=1\nmesh b sphere mat=M\nobj Ball mesh=b\n\
            paint a splat on=Ball at=0,-1,0 r=0.3 drops=0 rough=0.6 {RED}"),
        &d,
    );
    let (on, off) = ([0.0, -1.0, 0.0], [0.0, 1.0, 0.0]);
    let c = |slot, p| at(&s, &d, "Ball", slot, p);
    assert_eq!((c(TexSlot::Mr, on)[1], c(TexSlot::Mr, on)[2]), (153, 0));
    assert_eq!((c(TexSlot::Mr, off)[1], c(TexSlot::Mr, off)[2]), (13, 255));
    for slot in [TexSlot::Emit, TexSlot::Transmission, TexSlot::Clearcoat] {
        assert_eq!((c(slot, on)[0], c(slot, off)[0]), (0, 255), "{slot:?}");
    }
}

#[test]
fn drips_run_down_whatever_way_the_object_is_turned() {
    let d = dir("drip");
    for (rot, up) in [("0,0,0", [0.0, 0.0, 1.0]), ("0,180,0", [0.0, 0.0, -1.0]), ("0,90,0", [-1.0, 0.0, 0.0f32])] {
        let s = low(&format!("mesh c cube\nobj Box mesh=c rot={rot}\npaint a splat on=Box at=0,-1,0 r=0.15 drip=0.5 drops=0 {RED}"), &d);
        // painted texels in the half above and below the blob
        let red = |k: f32| {
            let side = if up[2] != 0.0 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0f32] };
            (0..=40).filter(|i| {
                let x = (*i as f32 / 40.0 - 0.5) * 0.3;
                at(&s, &d, "Box", TexSlot::Base, [up[0] * k + side[0] * x, -1.0, up[2] * k + side[2] * x])[1] == 0
            }).count()
        };
        assert!(red(-0.25) >= 3 && red(0.25) == 0, "{rot}: {} below, {} above", red(-0.25), red(0.25));
    }
}

#[test]
fn dirt_covers_what_it_is_asked_to_and_prefers_corners() {
    let d = dir("dirt");
    let part = |line: &str| {
        let s = low(&format!("mat W base=1,1,1\nmesh p plane mat=W size=2\nobj P mesh=p\npaint a dirt on=P gaps=0 alpha=1 color=0,0,0 soft=0 {line}"), &d);
        let n = (0..400).filter(|i| at(&s, &d, "P", TexSlot::Base, [(i % 20) as f32 * 0.1 - 0.95, (i / 20) as f32 * 0.1 - 0.95, 0.0])[0] < 128).count();
        n as f32 / 400.0
    };
    let (a, b, c) = (part("amount=0.2"), part("amount=0.5"), part("amount=0.9"));
    assert!((0.03..0.35).contains(&a) && (0.35..0.65).contains(&b) && c > 0.85, "{a} {b} {c}");
    // an L of two walls: the corner is dirtier than the open wall
    let mut m = PrimData::default();
    for (p, n) in [([[0., 0., 0.], [2., 0., 0.], [2., 2., 0.], [0., 2., 0.]], [0., 0., 1.]), ([[0., 0., 2.], [0., 0., 0.], [0., 2., 0.], [0., 2., 2.]], [1., 0., 0.0f32])] {
        let k = m.positions.len() as u32;
        m.positions.extend(p);
        m.normals.extend([n; 4]);
        m.indices.extend([k, k + 1, k + 2, k, k + 2, k + 3]);
    }
    let mut s = scene("mat W base=1,1,1\nmesh p plane mat=W\nobj P mesh=p\npaint a dirt on=P amount=0 gaps=1 alpha=1 color=0,0,0");
    s.meshes[0].src = MeshSrc::Inline(Box::new(kiln_ir::MeshData { prims: vec![m] }));
    let (s, _) = lowered(&s, &mut Assets::new(&d));
    let dark = |x: f32| (0..40).filter(|i| at(&s, &d, "P", TexSlot::Base, [x, 0.1 + *i as f32 * 0.045, 0.0])[0] < 200).count();
    assert!(dark(0.02) >= 30 && dark(1.0) == 0, "{} {}", dark(0.02), dark(1.0));
}

#[test]
fn pictures_are_made_once_and_old_ones_go() {
    let d = dir("once");
    let t = |r: f32| format!("mesh b sphere\nobj Ball mesh=b\npaint a splat on=Ball at=0,-1,0 r={r}");
    let files = || {
        let mut f: Vec<_> = std::fs::read_dir(d.join("tex/paint")).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name(), e.metadata().unwrap().modified().unwrap())).collect();
        f.sort();
        f
    };
    let a = low(&t(0.2), &d);
    let first = files();
    assert_eq!(low(&t(0.2), &d), a);
    assert_eq!(files(), first);
    for i in 0..8 {
        low(&t(0.21 + i as f32 * 0.01), &d);
    }
    let n = files().iter().filter(|f| f.0.to_string_lossy().ends_with(".json")).count();
    assert_eq!(n, 4);
    // a scene without paint is handed on as it is
    let s = scene("mesh b sphere\nobj Ball mesh=b");
    assert!(!kiln_geo::has_geo(&s));
}

#[test]
fn only_the_painted_part_changes_its_material() {
    let d = dir("parts");
    // two balls in one mesh, with one material for both or none at all
    for mats in ["mat=M", ""] {
        let mut s = scene(&format!("mat M base=0,0,1\nmesh b sphere {mats}\nobj Balls mesh=b\npaint a splat on=Balls at=0,-1,0 r=0.2"));
        let MeshSrc::Prim(p) = &s.meshes[0].src else { panic!() };
        let (a, mut b) = (kiln_io::prim::build(p).prims[0].clone(), kiln_io::prim::build(p).prims[0].clone());
        b.positions.iter_mut().for_each(|p| p[0] += 4.0);
        s.meshes[0].src = MeshSrc::Inline(Box::new(kiln_ir::MeshData { prims: vec![b, a] }));
        let (s, st) = lowered(&s, &mut Assets::new(&d));
        assert!(st.is_empty() && s.validate().is_empty(), "{st:?} {:?}", s.validate());
        let m: Vec<_> = s.obj_mats(&s.objects[0]).iter().map(|m| s.material(*m).unwrap().clone()).collect();
        assert_eq!((m.len(), m[0].tex.len()), (2, 0), "{mats}");
        assert!(m[1].tex.iter().any(|t| t.slot == TexSlot::Base), "{mats}");
    }
}

#[test]
fn copies_share_one_picture() {
    let d = dir("copies");
    let s = low(
        "mesh g plane size=10\nobj Ground mesh=g\nmesh b sphere\nobj Rock mesh=b\npaint a splat on=Rock at=0,-1,0 r=0.3\nobj Many mesh=g\ngeo Many scatter on=Ground inst=Rock density=0.3",
        &d,
    );
    let rock = s.objects.iter().find(|o| o.name == "Rock").unwrap();
    let copies: Vec<_> = s.objects.iter().filter(|o| o.name.starts_with("Many.")).collect();
    assert!(copies.len() > 5 && copies.iter().all(|c| c.mats == rock.mats && !c.mats.is_empty()), "{} {:?}", copies.len(), rock.mats);
}

#[test]
fn paint_lies_over_a_material_graph() {
    let d = dir("graph");
    let s = low("mat G { base = ramp(noise(obj, scale=4), #112233, #445566); rough = 0.3 } metal=0.5\nmesh b sphere mat=G\nobj Ball mesh=b\npaint a splat on=Ball at=0,-1,0 r=0.3", &d);
    let m = s.materials.last().unwrap();
    let g = m.graph.as_ref().unwrap();
    for ch in ["base", "rough", "metal"] {
        let Some(MatArg::N { node, .. }) = g.out(ch) else { panic!("{ch}: {:?}", g.out(ch)) };
        assert_eq!(g.nodes[*node as usize].kind, "mix", "{ch}");
        // nodes only look back
        for (i, n) in g.nodes.iter().enumerate() {
            assert!(n.args.iter().all(|a| !matches!(a.1, MatArg::N { node, .. } if node as usize >= i)), "{i}: {n:?}");
        }
    }
    assert!(g.out("transmission").is_none());
}

#[test]
fn a_stamp_stands_upright_on_a_wall() {
    let d = dir("stamp");
    // twice as wide as high: red, green over blue, nothing
    let mut b = vec![];
    let mut e = png::Encoder::new(&mut b, 64, 32);
    e.set_color(png::ColorType::Rgba);
    let px = |i: u32| match (i % 64 < 32, i / 64 < 16) {
        (true, true) => [255, 0, 0, 255],
        (false, true) => [0, 255, 0, 255],
        (true, false) => [0, 0, 255, 255],
        _ => [255, 255, 255, 0],
    };
    e.write_header().unwrap().write_image_data(&(0..64 * 32).flat_map(px).collect::<Vec<u8>>()).unwrap();
    std::fs::write(d.join("four.png"), b).unwrap();
    let (r, g, b, grey) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [124, 124, 124, 255]);
    let wall = "mat Grey base=0.2,0.2,0.2\nmesh c cube mat=Grey\nobj Box mesh=c";
    let four = |line: &str, p: [[f32; 3]; 4]| {
        let s = low(&format!("{wall}{line}"), &d);
        p.map(|p| at(&s, &d, "Box", TexSlot::Base, p))
    };
    // the front: right is +x, up is +z; the same place behind is bare
    let front = [[-0.3, -1.0, 0.15], [0.3, -1.0, 0.15], [-0.3, -1.0, -0.15], [0.3, -1.0, -0.15]];
    assert_eq!(four("\npaint p stamp on=Box at=0,-1,0 size=0.8 tex=\"four.png\"", front), [r, g, b, grey]);
    assert_eq!(four("\npaint p stamp on=Box at=0,-1,0 size=0.8 tex=\"four.png\"", front.map(|p| [p[0], 1.0, p[2]])), [grey; 4]);
    // the right side: right is +y; upside down
    let side = [[1.0, -0.3, 0.15], [1.0, 0.3, 0.15], [1.0, -0.3, -0.15], [1.0, 0.3, -0.15]];
    assert_eq!(four("\npaint p stamp on=Box at=1,0,0 size=0.8 tex=\"four.png\"", side), [r, g, b, grey]);
    assert_eq!(four("\npaint p stamp on=Box at=1,0,0 size=0.8 turn=180 tex=\"four.png\"", side), [grey, b, g, r]);
    // the object lies on its back: seen from above +y is up
    let top = [[-0.3, -1.0, -0.15], [0.3, -1.0, -0.15], [-0.3, -1.0, 0.15], [0.3, -1.0, 0.15]];
    assert_eq!(four(" rot=-90,0,0\npaint p stamp on=Box at=0,-1,0 size=0.8 tex=\"four.png\"", top), [b, grey, r, g]);
    let e = kiln_lang::parse("kiln 1\nscene s\nmesh c cube\nobj Box mesh=c\npaint p stamp on=Box at=0,-1,0\n").unwrap_err();
    assert!(e[0].msg.contains("tex= is missing"), "{e:?}");
    let t = kiln_lang::print(&scene(&format!("{wall}\npaint p stamp on=Box at=0,-1,0 size=0.8 tex=\"four.png\" turn=5")));
    assert!(t.contains("paint p stamp on=Box at=0,-1,0 size=0.8 turn=5 tex=\"four.png\"\n"), "{t}");
}

#[test]
fn mistakes_say_what_to_do() {
    let e = |l: &str| kiln_lang::parse(&format!("kiln 1\nscene s\nmesh c cube\nobj Box mesh=c\nobj Empty\n{l}\n")).unwrap_err()[0].to_string();
    assert!(e("paint a smear on=Box").contains("expected stroke, splat, dirt or stamp"));
    assert!(e("paint a stroke on=Box r=0.1").contains("at= is missing"));
    assert!(e("paint a stroke on=Box at=1,2").contains("x,y,z for each point"));
    assert!(e("paint a stroke at=0,0,1").contains("on= is missing"));
    assert!(e("paint a dirt on=Empty").contains("'Empty' has none"));
    assert!(e("paint a dirt on=Box\npaint a dirt on=Box").contains("two paint lines 'a'"));
    assert!(e("paint a dirt on=Box drip=1").contains("dirt takes"));
    // far off the object: said, not silently dropped
    let d = dir("far");
    let (_, st) = lowered(&scene("mesh c cube\nobj Box mesh=c\npaint a stroke on=Box at=50,0,0 r=0.1"), &mut Assets::new(&d));
    assert!(st[0].err.as_ref().unwrap().contains("away from the surface"), "{st:?}");
}

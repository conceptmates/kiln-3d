//! `geo X terrain`: land as a mesh, its masks, and what `place` grows on it.
use kiln_io::glb::Assets;
use kiln_ir::{MeshSrc, ObjKind, PrimData, Scene};
use std::collections::HashMap;

fn low(src: &str) -> (Scene, Vec<kiln_geo::Stat>) {
    let s = kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"));
    let (s, st) = kiln_io::geo::lowered(&s, &mut Assets::new("."));
    (s, st)
}
fn land(s: &Scene) -> &PrimData {
    let o = s.objects.iter().find(|o| o.name == "Land").expect("Land");
    let ObjKind::Mesh(m) = &o.kind else { panic!() };
    let MeshSrc::Inline(d) = &s.mesh(m.mesh).unwrap().src else {
        panic!()
    };
    &d.prims[0]
}
/// Every inner edge has a triangle on both sides: no cracks between coarse and fine parts.
fn whole(p: &PrimData, half: [f32; 2]) {
    let mut e: HashMap<(u32, u32), i32> = HashMap::new();
    for t in p.indices.chunks(3) {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            *e.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
        }
    }
    for ((a, b), n) in e {
        let rim = |i: u32| {
            let p = p.positions[i as usize];
            (0..2).any(|k| (p[k].abs() - half[k]).abs() < half[k] * 1e-4)
        };
        assert!(
            n == 0 || (rim(a) && rim(b)),
            "a crack at {:?}",
            p.positions[a as usize]
        );
    }
}

#[test]
fn land_is_whole_and_the_same_twice() {
    let line = "obj Land\ngeo Land terrain size=1000 seed=7 cells=128 snow=0.6\n";
    let (s, st) = low(line);
    assert!(st[0].err.is_none(), "{st:?}");
    let p = land(&s);
    whole(p, [500.0, 500.0]);
    let (lo, hi) = p
        .positions
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[2]), b.max(p[2])));
    assert!(lo > -20.0 && (235.0..320.0).contains(&hi), "{lo} {hi}");
    let down = p.normals.iter().filter(|n| n[2] <= 0.0).count();
    let under = p.normals.iter().filter(|n| n[2] <= -0.9).count();
    let all = p.normals.len();
    assert!(p.normals.iter().flatten().all(|x| x.is_finite()));
    // undercuts are few, and hardly any ceilings
    assert!(
        down * 20 < all && under * 400 < all,
        "{down} {under} of {all}"
    );
    assert_eq!(p.colors.len(), p.positions.len());
    assert!(s.materials.iter().any(|m| m.vertex_color));
    let (t, _) = low(line);
    assert_eq!(p, land(&t));
    let (t, _) = low(&line.replace("seed=7", "seed=8"));
    assert_ne!(p.positions, land(&t).positions);
    // the line comes back as it was
    let s = kiln_lang::parse(line).unwrap();
    assert!(kiln_lang::print(&s).contains("geo Land terrain size=1000 seed=7 snow=0.6 cells=128"));
}

#[test]
fn near_the_camera_it_is_finer() {
    let far = "render res=960x540\nobj Land\ngeo Land terrain size=1000 cells=256 form=hills\ncam C pos=0,-9000,2700 rot=75,0,0\n";
    let near = far.replace("0,-9000,2700", "0,-300,120");
    let (a, b) = (low(far).0, low(&near).0);
    let (a, b) = (land(&a), land(&b));
    whole(b, [500.0, 500.0]);
    assert!(
        b.indices.len() > 2 * a.indices.len(),
        "{} {}",
        a.indices.len(),
        b.indices.len()
    );
}

#[test]
fn trees_grow_where_grass_is() {
    let (s, st) = low("obj Land\ngeo Land terrain size=600 cells=128 seed=3\nmesh T cube size=1\nobj Tree mesh=T hide=true
obj Wood\ngeo Wood place on=Land inst=Tree count=400 mask=grass\n");
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    let trees: Vec<_> = s
        .objects
        .iter()
        .filter(|o| o.name.starts_with("Wood."))
        .collect();
    assert!(trees.len() > 100, "{}", trees.len());
    // grass ends at 0.6 of the height
    assert!(trees.iter().all(|o| o.xf.pos[2] < 0.8 * 168.0));
}

#[test]
fn a_wrong_word_is_told() {
    let e = |s: &str| format!("{:?}", kiln_lang::parse(s).unwrap_err());
    assert!(e("obj L\ngeo L terrain form=moon").contains("ridge peaks hills"));
    assert!(e("obj L\ngeo L terrain hight=3").contains("terrain takes size height"));
}

#[test]
fn it_takes_a_material_without_a_mesh() {
    let src = "mat M vcol=true rough=0.5\nobj Land mat=M\ngeo Land terrain size=100 cells=64\n";
    let s = kiln_lang::parse(src).unwrap();
    assert!(kiln_lang::print(&s).contains("obj Land mat=M"));
    let (s, _) = low(src);
    let o = s.objects.iter().find(|o| o.name == "Land").unwrap();
    assert_eq!(s.obj_mats(o), vec![s.materials[0].id]);
    let e = kiln_lang::parse("mat M\nobj Land mat=M\n").unwrap_err();
    assert!(e[0].msg.contains("without a mesh"), "{e:?}");
}

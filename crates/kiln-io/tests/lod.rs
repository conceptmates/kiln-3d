//! Detail levels: what a heavy scene draws, chosen for the camera.
use kiln_ir::ObjKind;

fn scene(copies: usize, cam: &str) -> kiln_ir::Scene {
    // 32,768 triangles each, 2 m wide, in a row away from the camera
    let mut t = String::from("mesh ball sphere r=1 seg=128 rings=129\nmat M\n");
    for i in 0..copies {
        t += &format!("obj B{i} mesh=ball mat=M pos=0,{},0\n", 4 << i.min(9));
    }
    t += cam;
    kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}"))
}

fn tris(s: &kiln_ir::Scene, name: &str) -> usize {
    let o = s.objects.iter().find(|o| o.name == name).expect(name);
    let ObjKind::Mesh(m) = &o.kind else { panic!() };
    match &s.mesh(m.mesh).expect("mesh").src {
        kiln_ir::MeshSrc::Inline(d) => kiln_geo::lod::count(d),
        kiln_ir::MeshSrc::Prim(p) => kiln_geo::lod::count(&kiln_io::prim::build(p)),
        kiln_ir::MeshSrc::Ref(_) => panic!(),
    }
}

fn level(s: &mut kiln_ir::Scene) -> Option<kiln_geo::lod::Report> {
    let mut a = kiln_io::glb::Assets::new(".");
    kiln_geo::lod::scene(s, &mut kiln_io::geo::Src::new(&mut a), 0.5, 500_000)
}

const CAM: &str = "cam C pos=0,0,0 rot=90,0,0 lens=50\nrender res=1920x1080\n";
/// More than the ball has 2 km away, where it is 3 pixels wide: 80, and by the rounding of a system's `sin` a few less.
const DOT: usize = 100;

#[test]
fn far_copies_get_lighter_meshes() {
    let mut s = scene(26, CAM);
    let r = level(&mut s).expect("heavy enough");
    assert!(r.after * 5 < r.before, "{r:?}");
    let n: Vec<usize> = (0..10).map(|i| tris(&s, &format!("B{i}"))).collect();
    assert!(n.windows(2).all(|w| w[1] <= w[0]), "{n:?}");
    // 3 m away a triangle covers many pixels: as it is; 2 km away the ball is a dot
    assert!(n[0] == 32_768 && n[3] < 8_000 && n[9] < DOT, "{n:?}");
    // objects at one distance share a mesh
    let of = |k: &str| match &s.objects.iter().find(|o| o.name == k).expect("o").kind {
        ObjKind::Mesh(m) => m.mesh,
        _ => panic!(),
    };
    assert_eq!(of("B9"), of("B20"));
}

/// Strands root in the triangles of the mesh, so a far coat on a lighter one would be another coat.
#[test]
fn a_mesh_with_strands_stays_whole() {
    let mut s = scene(26, CAM);
    let fur = kiln_lang::parse("mesh m plane size=1\nmat M\nobj A mesh=m mat=M\nstrands A count=100 length=0.05\n");
    let far = s.objects.iter_mut().find(|o| o.name == "B9").expect("B9");
    far.strands = fur.unwrap_or_else(|e| panic!("{e:?}")).objects[0].strands.clone();
    assert_eq!(far.strands.len(), 1);
    level(&mut s).expect("heavy enough");
    assert!(tris(&s, "B9") == 32_768 && tris(&s, "B20") < DOT);
}

#[test]
fn light_scenes_stay_as_they_are() {
    let mut s = scene(4, CAM);
    let was = s.clone();
    assert!(level(&mut s).is_none() && s == was);
}

#[test]
fn no_camera_no_levels() {
    let mut s = scene(26, "");
    assert!(level(&mut s).is_none());
}

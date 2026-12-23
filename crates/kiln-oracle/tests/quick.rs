//! The quick ways of the measuring give what the plain ways give.
use kiln_ir::{MeshData, PrimData};
use kiln_oracle::{geo::xform, Aabb, Anim, Geo, MeshCache, MeshGeo};

/// Numbers from 0 to 1, always the same ones.
fn chance() -> impl FnMut() -> f64 {
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as f64 / (1_u64 << 53) as f64
    }
}

#[test]
fn a_box_is_the_box_of_every_vertex() {
    let mut r = chance();
    for n in [1, 31, 32, 33, 97, 1023, 1025, 5000, 70_000] {
        // a cloud, and a long strip whose ends reach furthest
        for strip in [false, true] {
            let at = |i: usize, r: &mut dyn FnMut() -> f64| {
                let t = if strip { i as f64 / n as f64 * 40.0 } else { r() * 3.0 };
                [t as f32, (r() * 2.0 - 1.0) as f32, (r() * r() * 5.0) as f32]
            };
            let verts: Vec<_> = (0..n).map(|i| at(i, &mut r)).collect();
            let points = PrimData { mode: 0, positions: verts, ..Default::default() };
            let g = MeshGeo::from_data(&MeshData { prims: vec![points], ..Default::default() });
            for _ in 0..40 {
                let m: [[f64; 4]; 4] = std::array::from_fn(|i| {
                    std::array::from_fn(|k| match (i, k) {
                        (3, _) => f64::from(k == 3),
                        (_, 3) => r() * 900.0 - 450.0,
                        _ => r() * 4.0 - 2.0,
                    })
                });
                let all: Vec<_> = g.verts.iter().map(|v| xform(&m, *v)).collect();
                assert_eq!(g.bounds(&m), Aabb::of(&all), "{n} {strip}");
            }
        }
    }
}

/// Many files read at the same time are the meshes read one by one, and a file that is not there is told once per object.
#[test]
fn meshes_read_together_are_the_meshes_read_one_by_one() {
    let d = std::env::temp_dir().join(format!("kiln-quick-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let shapes = ["cube size=1", "sphere r=1 seg=40 rings=20", "torus", "cylinder", "cone"];
    let mut text = String::from("kiln 1\nscene s\n");
    for (i, p) in shapes.iter().enumerate() {
        let s = kiln_lang::parse(&format!("mesh m {p}\nobj A mesh=m\n")).unwrap();
        let mut a = kiln_io::glb::Assets::new(&d);
        let out = kiln_io::export::export(&s, &mut a).unwrap();
        std::fs::write(d.join(format!("{i}.glb")), out.glb).unwrap();
        text += &format!("mesh m{i} from \"{i}.glb#mesh:@0\"\nobj O{i} mesh=m{i} pos={i},0,1 rot=10,20,{i}\n");
    }
    text += "mesh gone from \"gone.glb#mesh:@0\"\nobj P mesh=gone\nobj Q mesh=gone\n";
    let s = kiln_lang::parse(&text).unwrap();
    let mut together = MeshCache::new(&d);
    let a = Geo::build(&s, &Anim::default(), &mut together, 0);
    let mut single = MeshCache::new(&d);
    s.meshes.iter().filter(|m| m.name != "gone").for_each(|m| drop(single.get(m).unwrap()));
    let b = Geo::build(&s, &Anim::default(), &mut single, 0);
    assert_eq!((a.insts.len(), a.warnings.len(), &a.warnings), (shapes.len(), 2, &b.warnings));
    for (x, y) in a.insts.iter().zip(&b.insts) {
        assert!(!x.mesh.tris.is_empty());
        assert_eq!((&x.name, x.bb, x.m), (&y.name, y.bb, y.m));
        assert_eq!((&x.mesh.verts, &x.mesh.idx, &x.mesh.tris, &x.mesh.prim), (&y.mesh.verts, &y.mesh.idx, &y.mesh.tris, &y.mesh.prim));
        assert_eq!((&x.mesh.skin, &x.mesh.loose, x.mesh.bb), (&y.mesh.skin, &y.mesh.loose, y.mesh.bb));
    }
    // both know the same files, and see when one changes
    assert!(together.assets.unchanged() && single.assets.unchanged());
    std::fs::write(d.join("3.glb"), "no glb").unwrap();
    assert!(!together.assets.unchanged() && !single.assets.unchanged());
    let _ = std::fs::remove_dir_all(&d);
}

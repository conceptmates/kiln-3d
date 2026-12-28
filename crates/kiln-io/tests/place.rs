//! `geo X place ...`: where the copies go.
use kiln_ir::{MeshSrc, ObjKind, Scene};

type Copy = ([f32; 3], [f32; 3], f32);

fn run(ground: &str, line: &str) -> (Scene, Vec<Copy>) {
    let src = format!(
        "mesh g {ground}\nmesh t cone r1=0.2 r2=0 depth=1\nmesh r cube size=1\nmat Leaf base=0.1,0.4,0.1\n\
         obj Ground mesh=g\nobj Tree mesh=t mat=Leaf hide=true\nobj Rock mesh=r hide=true\n\
         obj Road mesh=r scale=2,40,0.1\ncam C pos=0,-20,2 rot=90,0,0\n{line}\n"
    );
    let s = kiln_lang::parse(&src).unwrap_or_else(|e| panic!("{e:?}"));
    // the line survives printing
    let again = kiln_lang::parse(&kiln_lang::print(&s)).expect("prints what it reads");
    assert_eq!(again.objects, s.objects, "{}", kiln_lang::print(&s));
    let (low, st) = kiln_io::geo::lowered(&s, &mut kiln_io::glb::Assets::new("."));
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    let at = low
        .objects
        .iter()
        .filter(|o| o.tags.iter().any(|t| t == "geo"));
    let at = at.map(|o| (o.xf.pos, o.xf.rot, o.xf.scale[0])).collect();
    (low, at)
}

fn plan(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

#[test]
fn copies_keep_their_distance_and_clear_the_road() {
    let (_, c) = run(
        "plane size=40",
        "geo F place on=Ground inst=Tree,Rock:0.5 density=3 min=1.5 size=0.7..1.3 avoid=Road:2 seed=4",
    );
    assert!(c.len() > 250 && c.len() < 900, "{}", c.len());
    for (i, a) in c.iter().enumerate() {
        // the road is 2 wide: nothing within 2 m of its edge
        assert!(a.0[0].abs() > 3.0, "{:?}", a.0);
        assert!((0.7..=1.3).contains(&a.2));
        for b in &c[..i] {
            assert!(plan(a.0, b.0) >= 1.5 * (a.2 + b.2) * 0.5 - 1e-3);
        }
    }
    // a small lean, any heading
    assert!(c.iter().all(|a| a.1[0].hypot(a.1[1]) < 0.08));
    let right = c.iter().filter(|a| a.1[2] > 0.0).count() * 100 / c.len();
    assert!((35..65).contains(&right), "{right}%");
}

#[test]
fn slope_height_and_count() {
    // a sphere is every slope once
    let (_, c) = run(
        "sphere r=10 seg=64 rings=32",
        "geo F place on=Ground inst=Rock count=300 slope=0..30 height=0..20",
    );
    assert_eq!(c.len(), 300);
    for a in &c {
        // 30 degrees and 4 of soft edge: above cos(34) of the radius
        assert!(a.0[2] > 10.0 * 34f32.to_radians().cos() - 0.1, "{:?}", a.0);
    }
}

#[test]
fn far_copies_are_fewer_and_larger() {
    let line = "geo F place on=Ground inst=Tree density=1 seed=2";
    let (_, all) = run("plane size=200", line);
    let (_, c) = run("plane size=200", &format!("{line} fade=20,150"));
    let far = |c: &[Copy], a: f32, b: f32| {
        let d = |p: [f32; 3]| (p[0].powi(2) + (p[1] + 20.0).powi(2) + (p[2] - 2.0).powi(2)).sqrt();
        let v: Vec<f32> = c
            .iter()
            .filter(|x| (a..b).contains(&d(x.0)))
            .map(|x| x.2)
            .collect();
        (v.len(), v.iter().map(|s| s * s).sum::<f32>())
    };
    assert_eq!(
        far(&all, 0.0, 19.0),
        far(&c, 0.0, 19.0),
        "near ones are untouched"
    );
    let ((n0, a0), (n1, a1)) = (far(&all, 60.0, 70.0), far(&c, 60.0, 70.0));
    assert!(n1 * 3 < n0, "{n1} of {n0}");
    assert!((a1 / a0 - 1.0).abs() < 0.25, "the same cover: {a0} {a1}");
    assert!(far(&c, 151.0, 999.0).0 == 0);
}

#[test]
fn each_copy_can_have_its_own_colour() {
    let (s, c) = run(
        "plane size=20",
        "geo F place on=Ground inst=Tree count=60 tint=0.5",
    );
    assert_eq!(c.len(), 60);
    let mut m: Vec<_> = s
        .objects
        .iter()
        .filter(|o| o.tags.iter().any(|t| t == "geo") && matches!(o.kind, ObjKind::Mesh(_)))
        .map(|o| o.mats[0])
        .collect();
    m.sort();
    m.dedup();
    assert_eq!(m.len(), 6);
    let base: Vec<_> = s
        .materials
        .iter()
        .filter(|x| m.contains(&x.id))
        .map(|x| x.base)
        .collect();
    assert!(
        base.iter().all(|b| b[1] > b[0] && b[1] > b[2]),
        "still green: {base:?}"
    );
    assert!(
        !s.meshes.iter().any(|m| matches!(m.src, MeshSrc::Inline(_))),
        "shared mesh"
    );
}

/// The colour step of each copy, and where they stand to the millimetre.
fn colours(line: &str) -> (String, u64, Vec<Copy>) {
    let (s, c) = run("plane size=300", line);
    let copies = s.objects.iter().filter(|o| o.tags.iter().any(|t| t == "geo") && matches!(o.kind, ObjKind::Mesh(_)));
    let name = |o: &kiln_ir::Object| s.materials.iter().find(|m| m.id == o.mats[0]).map(|m| m.name.clone()).unwrap_or_default();
    let steps = copies.map(|o| name(o).chars().last().unwrap_or('-')).collect();
    let mm = c.iter().flat_map(|c| c.0.iter().chain(&c.1).chain([&c.2])).map(|x| (x * 1000.0).round() as i64 as u64);
    (steps, mm.fold(0xcbf2_9ce4_8422_2325, |h, x| (h ^ x).wrapping_mul(0x0100_0000_01b3)), c)
}

/// Without `tint_by=` a scene comes out as it did before the word was there.
#[test]
fn colours_by_chance_stay_as_they_were() {
    let line = "geo F place on=Ground inst=Tree count=60 min=2 tint=0.5 seed=4";
    let (steps, mm, _) = colours(line);
    assert_eq!((steps.as_str(), mm), ("331032250434531430110030504555442303221535221544343411540030", 16862014633967837211));
    let said = colours(&format!("{line} tint_by=chance"));
    assert_eq!((said.0, said.1), (steps, mm), "chance is the default");
}

/// `tint_by=place`: the same copies in groves. Neighbours are mostly alike, far ones are not.
#[test]
fn colours_by_place_make_groves() {
    let line = "geo F place on=Ground inst=Tree count=900 min=2 seed=4 tint=0.5";
    let (chance, mm, _) = colours(line);
    let (place, same, at) = colours(&format!("{line} tint_by=place"));
    assert_eq!(mm, same, "nothing moves");
    let alike = |c: &str, lo: f32, hi: f32| {
        let c = c.as_bytes();
        let (mut n, mut eq) = (0, 0);
        for i in 0..at.len() {
            for j in 0..i {
                if (lo..hi).contains(&plan(at[i].0, at[j].0)) {
                    n += 1;
                    eq += usize::from(c[i] == c[j]);
                }
            }
        }
        eq as f32 / n as f32
    };
    let (near, far, mixed) = (alike(&place, 0.0, 8.0), alike(&place, 100.0, 140.0), alike(&chance, 0.0, 8.0));
    let mut used: Vec<_> = place.chars().collect();
    used.sort();
    used.dedup();
    eprintln!("alike: neighbours {near:.2}, far {far:.2}, by chance {mixed:.2}, {} colours", used.len());
    assert!(near > 0.45 && near > 1.6 * far && mixed < 0.25, "{near} {far} {mixed}");
    // a small part stays chance, and no colour is lost
    assert!(near < 0.95 && used.len() >= 5, "{near} {used:?}");
    // smaller groves for grass; the word alone brings a colour
    assert_ne!(place, colours(&format!("{line} tint_by=place,8")).0);
    assert!(colours("geo F place on=Ground inst=Tree count=90 tint_by=place").0.contains(|c: char| c.is_ascii_digit()));
}

#[test]
fn mistakes_say_what_fits() {
    for (line, say) in [
        ("geo F place on=Ground", "inst"),
        ("geo F place on=Ground inst=Tree slope=steep", "degrees"),
        ("geo F place on=Ground inst=Tree spacing=2", "min"),
        ("geo F place on=Ground inst=Palm", "Palm"),
        ("geo F place on=Ground inst=Tree tint=0.3 tint_by=wind", "chance"),
        ("geo F place on=Ground inst=Tree tint=0.3 tint_by=40", "chance"),
    ] {
        let src = format!("mesh g plane\nobj Ground mesh=g\nobj Tree mesh=g\n{line}\n");
        let e = kiln_lang::parse(&src).expect_err(line);
        let t = format!("{:?}", e[0]);
        assert!(t.contains(say), "{line}: {t}");
    }
}

#[test]
fn tinted_copies_share_one_shape() {
    let src = "mesh g plane size=20\nmesh t sphere r=0.2\nmat Leaf base=0.1,0.4,0.1\nmat Bark base=0.2,0.1,0.05\n\
               obj Ground mesh=g\nobj Tree mesh=t mat=Leaf hide=true\n\
               geo F place on=Ground inst=Tree count=60 tint=0.5\n";
    let mut s = kiln_lang::parse(src).expect("scene");
    // a tree in two materials
    let m = s.meshes.iter().position(|m| m.name == "t").expect("t");
    let MeshSrc::Prim(p) = &s.meshes[m].src else {
        panic!()
    };
    let mut d = kiln_io::prim::build(p);
    d.prims.push(d.prims[0].clone());
    s.meshes[m].src = MeshSrc::Inline(Box::new(d));
    let mats: Vec<_> = s.materials.iter().map(|m| m.id).collect();
    s.meshes[m].mats = mats;
    let o = s.objects.iter_mut().find(|o| o.name == "Tree");
    o.expect("Tree").mats.clear();
    let mut a = kiln_io::glb::Assets::new(".");
    let (low, st) = kiln_io::geo::lowered(&s, &mut a);
    assert_eq!(st[0].instances, 60);
    let copies = low.objects.iter().filter(|o| o.tags == ["geo"]);
    assert!(copies.clone().all(|o| o.mats.len() == 1));
    assert_eq!(copies.count(), 120, "one object per material");
    let made = |m: &&kiln_ir::Mesh| matches!(m.src, MeshSrc::Inline(_));
    assert_eq!(
        low.meshes.iter().filter(made).count(),
        3,
        "the tree, its two parts"
    );
    // in the file: 12 meshes in their colours, two sets of vertices
    let ex = kiln_io::export::export(&low, &mut a).expect("export");
    let j: serde_json::Value =
        serde_json::from_slice(kiln_io::glb::split(&ex.glb).expect("glb").0).expect("json");
    let mut pos = std::collections::BTreeSet::new();
    let mut looks = std::collections::BTreeSet::new();
    for p in j["meshes"].as_array().expect("meshes").iter() {
        for p in p["primitives"].as_array().expect("primitives") {
            pos.insert(p["attributes"]["POSITION"].as_u64());
            looks.insert((p["attributes"]["POSITION"].as_u64(), p["material"].as_u64()));
        }
    }
    // the ground, the hidden tree and the parts
    assert!(pos.len() <= 5, "{pos:?}");
    assert!(looks.len() >= 13, "{looks:?}");
}

#[test]
fn copies_stand_on_the_relief() {
    let dir = std::env::temp_dir().join(format!("kiln-place-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    // a ramp: black at u = 0, white at u = 1
    let mut png = vec![];
    let mut e = png::Encoder::new(&mut png, 64, 1);
    e.set_color(png::ColorType::Grayscale);
    let mut w = e.write_header().expect("png");
    let row: Vec<u8> = (0..64).map(|x| x * 4).collect();
    w.write_image_data(&row).expect("png");
    w.finish().expect("png");
    std::fs::write(dir.join("ramp.png"), png).expect("write");
    let src = "mesh g plane size=20\nmesh t cube size=0.1\n\
               obj Ground mesh=g disp=\"ramp.png\" height=10\nobj Tree mesh=t hide=true\n\
               geo F place on=Ground inst=Tree count=200 seed=3\ncam C pos=0,-20,9 rot=70,0,0\n";
    let s = kiln_lang::parse(src).expect("scene");
    let (low, _) = kiln_io::geo::lowered(&s, &mut kiln_io::glb::Assets::new(&dir));
    let at: Vec<[f32; 3]> = low
        .objects
        .iter()
        .filter(|o| o.tags == ["geo"])
        .map(|o| o.xf.pos)
        .collect();
    assert_eq!(at.len(), 200);
    // the picture repeats, so the last pixel at each end leads over to the other
    for p in at.iter().filter(|p| p[0].abs() < 9.0) {
        let u = p[0] / 20.0 + 0.5;
        assert!((p[2] - 10.0 * u).abs() < 0.35, "{p:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn gathers_at_an_object_and_at_the_copies_of_another_line() {
    let at_road = "geo F place on=Ground inst=Tree density=4 near=Road:2 seed=4";
    let (_, c) = run("plane size=40", at_road);
    // the road is 2 wide: thick on it, thinner beside it, none past 2 m from its edge
    let beside = |a: f32, b: f32| c.iter().filter(|p| (a..b).contains(&p.0[0].abs())).count();
    assert!(
        c.iter().all(|a| a.0[0].abs() <= 3.0) && c.len() > 300,
        "{}",
        c.len()
    );
    assert!(
        beside(0.0, 1.0) > 3 * beside(2.0, 3.0),
        "{} {}",
        beside(0.0, 1.0),
        beside(2.0, 3.0)
    );

    // the line that asks may come first; copies of Wood have a square foot of 1 m
    let two = "geo Leaf place on=Ground inst=Tree density=6 near=Wood:1 seed=2\n\
               geo Clear place on=Ground inst=Tree density=2 avoid=Wood:1 seed=3\n\
               geo Wood place on=Ground inst=Rock count=12 min=6 tilt=0 seed=9";
    let (low, _) = run("plane size=40", two);
    let of = |n: &str| -> Vec<[f32; 3]> {
        let own = low.objects.iter().filter(|o| o.name.starts_with(n));
        own.map(|o| o.xf.pos).collect()
    };
    let (wood, leaf, clear) = (of("Wood."), of("Leaf."), of("Clear."));
    assert_eq!(wood.len(), 12);
    let far = |p: &[f32; 3]| wood.iter().map(|w| plan(*p, *w)).fold(f32::MAX, f32::min);
    assert!(
        leaf.len() > 100 && leaf.iter().all(|p| far(p) < 1.0 + 0.72),
        "{}",
        leaf.len()
    );
    assert!(
        clear.len() > 1000 && clear.iter().all(|p| far(p) > 1.49),
        "{}",
        clear.len()
    );
}

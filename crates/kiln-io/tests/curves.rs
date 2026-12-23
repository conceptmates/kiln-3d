//! `geo X curve|lathe|loft|text|svg`: one line is a solid.
use kiln_ir::{MeshSrc, ObjKind, Scene};

fn low(src: &str, dir: &str) -> (Scene, Vec<kiln_geo::Stat>) {
    let s = kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"));
    // the lines survive printing
    let text = kiln_lang::print(&s);
    let again = kiln_lang::parse(&text).unwrap_or_else(|e| panic!("{text}\n{e:?}"));
    assert_eq!(again.objects, s.objects, "{text}");
    assert_eq!(kiln_lang::print(&again), text);
    let (low, st) = kiln_io::geo::lowered(&s, &mut kiln_io::glb::Assets::new(dir));
    (low, st)
}

/// Lowest and highest corner of the mesh of `name`, and how many colours it has.
fn mesh(s: &Scene, name: &str) -> ([f32; 3], [f32; 3], usize) {
    let o = s.objects.iter().find(|o| o.name == name).unwrap();
    let ObjKind::Mesh(m) = &o.kind else { panic!("{name} has no mesh") };
    let m = s.meshes.iter().find(|x| x.id == m.mesh).unwrap();
    let MeshSrc::Inline(d) = &m.src else { panic!() };
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in d.prims.iter().flat_map(|p| &p.positions) {
        for k in 0..3 {
            (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k]));
        }
    }
    assert!(m.mats.iter().all(|m| s.materials.iter().any(|x| x.id == *m)));
    (lo, hi, m.mats.len())
}

#[test]
fn a_line_becomes_a_solid() {
    let d = std::env::temp_dir().join(format!("kiln-curves-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let svg = "<svg viewBox='0 0 10 10'><rect width='10' height='10' fill='red'/><circle cx='5' cy='5' r='2' fill='#00f'/><text>x</text></svg>";
    std::fs::write(d.join("logo.svg"), svg).unwrap();
    let src = "mat Red base=1,0,0\nobj A pos=0,0,3\nobj B pos=4,0,3\n\
        obj Cable mat=Red pos=1,0,0\ngeo Cable curve path=A,B shape=round:0.1\n\
        geo Vase lathe path=\"0,0 0.5,0 0.3,1\"\n\
        geo Hull loft shapes=\"box:1,1 round:0.4\" path=\"0,0,0 0,0,2\"\n\
        geo Logo svg file=\"logo.svg\" size=2 depth=0.1\n";
    let (s, st) = low(src, d.to_str().unwrap());
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    // the cable hangs between the objects though its own object stands elsewhere
    let (lo, hi, mats) = mesh(&s, "Cable");
    assert!((lo[0] + 1.0).abs() < 0.01 && (hi[0] - 3.0).abs() < 0.01 && (lo[2] - 2.9).abs() < 0.01 && mats <= 1, "{lo:?} {hi:?} {mats}");
    assert!((mesh(&s, "Vase").1[2] - 1.0).abs() < 1e-5);
    assert!((mesh(&s, "Hull").1[2] - 2.0).abs() < 1e-5);
    let (lo, hi, mats) = mesh(&s, "Logo");
    assert!(mats == 2 && (hi[2] - lo[2] - 2.0).abs() < 1e-4 && (lo[1] + 0.1).abs() < 1e-4, "{lo:?} {hi:?} {mats}");
    assert!(st.iter().any(|x| x.obj == "Logo" && !x.note.is_empty()), "says what is left out: {st:?}");
    // a file that is not there is an error of that object only
    let (_, st) = low("geo Logo svg file=\"no.svg\"\ngeo Vase lathe path=\"0,0 0.5,0 0.3,1\"\n", ".");
    assert!(st.iter().any(|x| x.obj == "Logo" && x.err.as_ref().is_some_and(|e| e.contains("no.svg"))), "{st:?}");
    assert!(st.iter().any(|x| x.obj == "Vase" && x.err.is_none()));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn mistakes_have_a_line_and_a_hint() {
    for (line, want) in [
        ("geo A curve path=\"0,0,0 1,0\"", "x,y,z"),
        ("geo A curve path=\"0,0,0 1,0,0\" colour=3", "colour"),
        ("geo A curve path=Nobody,Noone", "Nobody"),
        ("geo A lathe path=\"0,0 -1,1\"", "radius"),
        ("geo A text size=2", "text="),
    ] {
        let e = kiln_lang::parse(&format!("obj A\n{line}\n")).unwrap_err();
        assert!(e.iter().any(|e| e.line == 2 && format!("{e:?}").contains(want)), "{line}: {e:?}");
    }
}

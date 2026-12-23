//! Cycles XML export of an IR-only scene.
use kiln_cycles::xml::Exporter;
use std::path::Path;

#[test]
fn exports_camera_lights_meshes_and_shaders() {
    let s = kiln_lang::parse(
        r#"kiln 1
scene t
timeline fps=24 frames=1..2
render mode=blender res=320x180
world color=0.2,0.2,0.25 strength=1
mat red base=0.8,0.1,0.1 rough=0.4 emit=1,1,1 emit_strength=2
mesh Box cube size=1 mat=red
obj A mesh=Box pos=0,0,0.5
light Key area power=100 size=1,1 pos=0,-2,3
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
"#,
    )
    .unwrap();
    let tmp = std::env::temp_dir().join("kiln-cycles-xml-test");
    let mut ex = Exporter::new(&s, Path::new("."), &tmp, &tmp).unwrap();
    let f = ex.frame(1).unwrap();
    assert_eq!((f.width, f.height, f.lights, f.objects), (320, 180, 1, 1));
    assert_eq!(f.triangles, 12);
    for needle in [
        "<camera camera_type=\"perspective\"",
        "light_type=\"area\" strength=\"100 100 100\"",
        "<principled_bsdf",
        "emission_strength=\"2\"",
        "interpolation=\"smooth\"",
    ] {
        assert!(f.xml.contains(needle), "missing {needle}");
    }
}

/// `mat bevel=` reaches standalone Cycles: the Bevel node's output is linked by its Cycles socket
/// name (`bevel`; `normal` was "Unknown output socket" there, so Cycles dropped the node and
/// rendered no bevel), and a normal map still feeds the Bevel node.
#[test]
fn bevel_links_by_its_cycles_socket_name() {
    let s = kiln_lang::parse(
        r#"kiln 1
scene t
render mode=blender res=64x36
mat red base=0.8,0.1,0.1 rough=0.4 bevel=0.02
mesh Box cube size=1 mat=red
obj A mesh=Box
cam Cam pos=0,-6,1.5 rot=80,0,0
"#,
    )
    .unwrap();
    let tmp = std::env::temp_dir().join("kiln-cycles-xml-bevel");
    let mut ex = Exporter::new(&s, Path::new("."), &tmp, &tmp).unwrap();
    let x = ex.frame(1).unwrap().xml;
    let node = x
        .lines()
        .find(|l| l.contains("<bevel "))
        .and_then(|l| l.split("name=\"").nth(1))
        .and_then(|l| l.split('"').next())
        .expect("bevel node")
        .to_string();
    assert!(x.contains("radius=\"0.02\""), "{x}");
    assert!(
        x.contains(&format!("<connect from=\"{node} bevel\" to=")),
        "bevel output not linked by its Cycles name:\n{x}"
    );
    assert!(!x.contains(&format!("from=\"{node} normal\"")));
}

/// `vis` keys decide over `hide=`, both ways, as in the other renderers.
#[test]
fn vis_keys_win_over_hide() {
    let s = kiln_lang::parse(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..10\nmesh Box cube size=1\nobj A mesh=Box hide=true\nobj B mesh=Box pos=3,0,0\nobj C mesh=Box pos=6,0,0 hide=true\n\
         cam Cam pos=0,-9,1 rot=90,0,0\nclip c\ntrack c A.vis step 0:0 5:1\ntrack c B.vis step 0:1 5:0\n",
    )
    .unwrap();
    let tmp = std::env::temp_dir().join("kiln-cycles-xml-vis");
    let mut ex = Exporter::new(&s, Path::new("."), &tmp, &tmp).unwrap();
    let id = |n: &str| s.objects.iter().find(|o| o.name == n).unwrap().id.0;
    for (f, seen) in [(1, "B"), (6, "A")] {
        let r = ex.frame(f).unwrap();
        assert!(r.objects == 1 && r.xml.contains(&format!("name=\"o{}_0\"", id(seen))), "frame {f} shows {seen}");
    }
}

/// What this exporter does not draw is said, so the scene goes to Blender's own Cycles.
#[test]
fn what_is_not_drawn_is_named() {
    let no = |lines: &str| {
        let t = format!("kiln 1\nscene t\nmesh Box cube size=1\n{lines}cam Cam pos=0,-9,1 rot=90,0,0\n");
        kiln_cycles::xml::unsupported(&kiln_lang::parse(&t).unwrap())
    };
    let plain = "obj A mesh=Box\nlight L area power=60 pos=0,0,3\n";
    assert!(no(plain).is_empty());
    assert_eq!(no(&plain.replace("power=60", "power=60 only=A")), ["only= of L"]);
    assert_eq!(no(&plain.replace("obj A mesh=Box", "obj A mesh=Box shadow_catcher=true")), ["shadow_catcher= or holdout= of A"]);
    assert_eq!(no(&plain.replace("obj A mesh=Box", "obj A mesh=Box holdout=true")), ["shadow_catcher= or holdout= of A"]);
    assert_eq!(no(&format!("render round=auto\n{plain}")), ["rounded edges (render round=)"]);
}

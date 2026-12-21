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

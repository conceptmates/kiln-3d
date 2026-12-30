//! `import "Nora.dna" face=..`: a MetaHuman's meshes with an expression in them, or with a clip that moves them.
use kiln_io::convert::files::dna::{Dna, Group, Lods, Shell};
use kiln_mcp::tools::{Config, Server};
use serde_json::json;
use std::path::{Path, PathBuf};

/// A chin of one square, 10 cm in front of the jaw it hangs on; the jaw turns down by 30 degrees.
fn chin() -> Vec<u8> {
    let one = || Lods { rows: vec![0], lists: vec![vec![0]] };
    let d = Dna {
        version: [2, 4],
        name: "Nora".into(),
        axes: [0, 2, 4],
        levels: [1, 0],
        lods: [one(), one(), one(), one()],
        raw: ["CTRL_expressions.jawOpen", "CTRL_expressions.mouthCornerPullL"].map(String::from).to_vec(),
        joints: vec!["jaw".into()],
        meshes: vec!["head_lod0_mesh".into()],
        parents: vec![0],
        rest: [vec![[0.0, 150.0, 0.0]], vec![[0.0; 3]]],
        size: [9, 2],
        groups: vec![Group { rows: vec![1], from: vec![0], to: vec![3], values: vec![30.0], joints: vec![0] }],
        shells: vec![Shell {
            pos: vec![[-1.0, 150.0, 10.0], [1.0, 150.0, 10.0], [1.0, 152.0, 10.0], [-1.0, 152.0, 10.0]],
            uv: [vec![0.0], vec![0.0]],
            nor: vec![[0.0, 0.0, 1.0]],
            corners: [vec![0, 1, 2, 3], vec![0; 4], vec![0; 4]],
            faces: vec![vec![0, 1, 2, 3]],
            most: 1,
            skin: vec![(vec![1.0], vec![0]); 4],
            targets: vec![],
        }],
        ..Default::default()
    };
    d.write()
}

fn scene(name: &str) -> (PathBuf, Server) {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("faces-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("Nora.dna"), chin()).unwrap();
    let mut s = Server::new(Config::stub(d.clone(), 0));
    assert!(!s.call("scene", &json!({"open": "r.kiln"})).1);
    (d, s)
}

fn edit(s: &mut Server, t: &str) -> (String, bool) {
    s.call("edit", &json!({"kiln": t}))
}

/// The lowest point of the first mesh as it stands in the file.
fn lowest(d: &Path) -> f32 {
    let s = kiln_lang::parse(&std::fs::read_to_string(d.join("r.kiln")).unwrap()).unwrap();
    let kiln_ir::MeshSrc::Ref(f) = &s.meshes[0].src else { panic!() };
    let m = kiln_io::load::mesh_data(&mut kiln_io::glb::Assets::new(d), f).unwrap();
    m.prims[0].positions.iter().map(|p| p[2]).fold(f32::MAX, f32::min)
}

#[test]
fn an_expression_is_in_the_mesh() {
    let (d, mut s) = scene("still");
    let (t, e) = edit(&mut s, "import \"Nora.dna\" face=jawOpen");
    assert!(!e && t.contains("no pictures"), "{t}");
    // 30 degrees down on 10 cm
    assert!((lowest(&d) - 1.45).abs() < 1e-4, "{}", lowest(&d));
    let text = std::fs::read_to_string(d.join("r.kiln")).unwrap();
    assert!(!text.contains("clip ") && !text.contains("targets=") && !text.contains("skin"), "{text}");
    // what this face cannot do is said, what no face can is an error
    let (t, e) = edit(&mut s, "import \"Nora.dna\" face=smile,0.5 at=1,0,0");
    assert!(!e && t.contains("no control eyeCheekRaise, eyeSquintInner, mouthDimple"), "{t}");
    let (t, e) = edit(&mut s, "import \"Nora.dna\" face=jawOpne");
    assert!(e && t.contains("like it: jawOpen"), "{t}");
    std::fs::write(d.join("a.obj"), "v 0 0 0\nv 1 0 0\nv 0 2 0\nf 1 2 3\n").unwrap();
    let (t, e) = edit(&mut s, "import \"a.obj\" face=smile");
    assert!(e && t.contains(".dna"), "{t}");
}

/// The frames of the poses are those of the scene, also when its frame rate stands in the same edit.
#[test]
fn a_movement_keeps_its_frames() {
    let (d, mut s) = scene("moving");
    let (t, e) = edit(&mut s, "timeline fps=24 frames=0..48\nimport \"Nora.dna\" face=\"0:rest 12:jawOpen 36:rest\"");
    assert!(!e, "{t}");
    let s = kiln_lang::parse(&std::fs::read_to_string(d.join("r.kiln")).unwrap()).unwrap();
    assert_eq!((s.clips.len(), s.timeline.end), (1, 48));
    let mut a = kiln_io::glb::Assets::new(&d);
    let (t, skipped) = kiln_io::load::clip_tracks(&s, &s.clips[0], &mut a).unwrap();
    assert_eq!((t.len(), skipped, t[0].prop), (1, 0, kiln_ir::Prop::Morph));
    // the first shape is the open jaw, the others lie on the way there
    let open = |f: f32| kiln_io::extras::sample(&t[0], f)[0];
    assert!(open(0.0) == 0.0 && (open(12.0) - 1.0).abs() < 1e-4 && open(6.0) < 0.01 && open(36.0) < 1e-4, "{} {}", open(6.0), open(12.0));
}

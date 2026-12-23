//! Small files in, and out again.
use kiln_files::{parse, write, Keys, Opts};

const CUBE: &str = "mtllib c.mtl
o Box
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
v 0 0 1
v 1 0 1
v 1 1 1
v 0 1 1
usemtl red
f 4 3 2 1
f 5 6 7 8
f 1 2 6 5
usemtl blue
f 2 3 7 6
f 3 4 8 7
f -4 -8 -5 -1
";

fn at(dir: &str) -> Opts {
    let dir = std::env::temp_dir().join(format!("kiln-files-{dir}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Opts { dir, name: "x".into(), ..Default::default() }
}

#[test]
fn obj_with_materials_and_back() {
    let o = at("obj");
    std::fs::write(o.dir.join("c.mtl"), "newmtl red\nKd 1 0 0\nPr 0.25\nnewmtl blue\nKd 0 0 1\nd 0.5\nmap_Kd -s 1 1 1 C:\\tex\\Wood.TGA\n").unwrap();
    // a 2 x 1 TGA, named in another case
    let mut tga = vec![0u8, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0, 24, 0x20];
    tga.extend([0, 0, 255, 0, 255, 0]);
    std::fs::write(o.dir.join("wood.tga"), tga).unwrap();
    let m = parse("obj", CUBE.as_bytes(), &o).unwrap();
    assert_eq!((m.triangles(), m.meshes[0].prims.len(), m.nodes[0].name.as_str()), (12, 2, "Box"));
    assert_eq!((m.mats[0].base, m.mats[0].rough), ([1.0, 0.0, 0.0, 1.0], 0.25));
    assert_eq!((m.mats[1].base[3], m.mats[1].base_tex, m.images[0].mime), (0.5, Some(0), "image/png"));
    for k in ["obj", "stl", "ply"] {
        let f = write(&m, k, "x").unwrap();
        for (n, b) in &f {
            std::fs::write(o.dir.join(n), b).unwrap();
        }
        // STL is written in millimetres and read back as such
        let r = parse(k, &f[0].1, &o).unwrap();
        assert_eq!(r.triangles(), 12, "{k}");
        let top = |m: &kiln_files::Model| m.meshes[0].prims.iter().flat_map(|p| &p.pos).fold([f32::MIN; 3], |a, v| [0, 1, 2].map(|i| a[i].max(v[i])));
        let t = top(&r);
        assert!(t.iter().zip(top(&m)).all(|(a, b)| (a - b).abs() < 1e-5), "{k}: {t:?}");
    }
    let r = parse("obj", &std::fs::read(o.dir.join("x.obj")).unwrap(), &o).unwrap();
    assert_eq!((r.mats[0].rough, r.mats[1].base_tex), (0.25, Some(0)));
    std::fs::remove_dir_all(&o.dir).unwrap();
}

#[test]
fn broken_files_are_errors() {
    let o = Opts::default();
    let bad = |k: &str, b: &[u8], want: &str| {
        let e = parse(k, b, &o).unwrap_err().0;
        assert!(e.contains(want), "{k}: {e}");
    };
    bad("obj", b"v 0 0 0\nf 1 2 3\n", "line 2: point 2 does not exist");
    bad("obj", b"v 0 0\n", "line 1: 3 numbers");
    bad("obj", b"hello", "no faces");
    let mut stl = vec![0u8; 84];
    stl[80..84].copy_from_slice(&u32::MAX.to_le_bytes());
    bad("stl", &stl, "cut off");
    bad("stl", b"solid a\nfacet normal 0 0 1\nvertex 1 2 x\n", "line 3");
    let ply = |n: &str, body: &str| format!("ply\nformat ascii 1.0\nelement vertex {n}\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n{body}").into_bytes();
    bad("ply", &ply("4000000000", "0 0 0\n"), "cut off");
    bad("ply", &ply("1", "0 0 0\n3 0 1 2\n"), "point 1 does not exist");
    bad("ply", &ply("1", "0 0 0\n4000000000 0\n"), "does not fit");
    bad("ply", b"ply\nformat ascii", "no end");
    bad("bvh", b"HIERARCHY\nROOT a\n{ OFFSET 0 0 0 CHANNELS 3 Xrotation Yrotation Zrotation }\nMOTION\nFrames: 99999999\nFrame Time: 0.03\n1 2 3\n", "cut off");
    assert!(parse("fbx", b"Kaydara FBX Binary  \0\x1a\0\xe8\x1c\0\0garbage", &o).is_err());
    assert!(parse("fbx", b"", &o).is_err());
}

#[test]
fn bvh_moves() {
    let t = "HIERARCHY\nROOT Hips\n{\n OFFSET 0 90 0\n CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation\n JOINT Spine\n {\n  OFFSET 0 20 0\n  CHANNELS 3 Zrotation Xrotation Yrotation\n  End Site\n  {\n   OFFSET 0 30 0\n  }\n }\n}\nMOTION\nFrames: 2\nFrame Time: 0.05\n0 90 0 0 0 0 0 0 0\n0 95 10 0 0 0 90 0 0\n";
    let m = parse("bvh", t.as_bytes(), &Opts::default()).unwrap();
    assert_eq!((m.nodes.len(), m.nodes[1].parent), (2, Some(0)));
    assert!((m.nodes[0].t[1] - 0.9).abs() < 1e-6, "centimetres");
    let Some((1, Keys::Turn(k))) = m.clips[0].tracks.iter().find(|t| t.0 == 1) else { panic!() };
    assert_eq!(k.len(), 2);
    assert!((k[1].1[2] - 0.5f32.sqrt()).abs() < 1e-5);
}

#[test]
fn fbx_text() {
    // one triangle, in centimetres with Z up
    let t = r#"; FBX 7.4.0 project file
FBXHeaderExtension:  { FBXVersion: 7400 }
GlobalSettings:  { Version: 1000
 Properties70:  {
  P: "UpAxis", "int", "Integer", "",2
  P: "UpAxisSign", "int", "Integer", "",1
  P: "FrontAxis", "int", "Integer", "",1
  P: "FrontAxisSign", "int", "Integer", "",-1
  P: "CoordAxis", "int", "Integer", "",0
  P: "CoordAxisSign", "int", "Integer", "",1
  P: "UnitScaleFactor", "double", "Number", "",1
 } }
Objects:  {
 Geometry: 10, "Geometry::Tri", "Mesh" {
  Vertices: *9 { a: 0,0,0,100,0,0,0,0,200 }
  PolygonVertexIndex: *3 { a: 0,1,-3 }
 }
 Model: 20, "Model::Leaf", "Mesh" { Version: 232 }
 Material: 30, "Material::green", "" { ShadingModel: "phong"
  Properties70:  { P: "DiffuseColor", "Color", "", "A",0,1,0 } }
}
Connections:  { C: "OO",10,20
 C: "OO",20,0
 C: "OO",30,20 }
"#;
    let m = parse("fbx", t.as_bytes(), &Opts::default()).unwrap();
    let n = m.nodes.iter().position(|n| n.name == "Leaf").unwrap();
    assert_eq!((m.triangles(), m.nodes[n].mesh, m.mats[0].base[1]), (1, Some(0), 1.0));
    let (w, p) = (m.world(n), &m.meshes[0].prims[0].pos);
    let y = p.iter().map(|v| w[1][0] * f64::from(v[0]) + w[1][1] * f64::from(v[1]) + w[1][2] * f64::from(v[2]) + w[1][3]).fold(f64::MIN, f64::max);
    assert!((y - 2.0).abs() < 1e-6, "2 m high: {y}");
}

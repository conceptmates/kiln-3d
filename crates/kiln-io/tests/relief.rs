//! Relief from the height picture of a material: `height_tex=`, `relief=`.
use kiln_geo::relief::Raised;
use kiln_io::glb::Assets;
use kiln_ir::{MeshData, MeshSrc, ObjKind, Scene, TexSlot};

/// A folder with a height picture of four waves across, in every kind of PNG scans come in.
fn dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kiln-relief-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let grey = |x: u32| {
        let w = (std::f64::consts::TAU * 4.0 * (f64::from(x) + 0.5) / 256.0).sin();
        ((w * 0.5 + 0.5) * 255.0).round() as u8
    };
    for (f, kind, n) in [
        ("grey.png", png::ColorType::Grayscale, 1),
        ("alpha.png", png::ColorType::GrayscaleAlpha, 2),
        ("rgb.png", png::ColorType::Rgb, 3),
        ("rgba.png", png::ColorType::Rgba, 4),
    ] {
        let mut b = vec![];
        let mut e = png::Encoder::new(&mut b, 256, 8);
        e.set_color(kind);
        let one = |x: u32| {
            (0..n).map(move |c| if (n, c) == (2, 1) || c == 3 { 255 } else { grey(x) })
        };
        let px: Vec<u8> = (0..2048u32).flat_map(|i| one(i % 256)).collect();
        let mut w = e.write_header().expect("png");
        w.write_image_data(&px).expect("png");
        drop(w);
        std::fs::write(dir.join(f), b).expect("write");
    }
    dir
}

/// The scene as it is drawn, what became of each object, and the mesh of the object `a`.
fn run(dir: &std::path::Path, src: &str) -> (Scene, Vec<Raised>, MeshData) {
    let s = kiln_lang::parse(&format!("render res=960x540\n{src}")).unwrap_or_else(|e| panic!("{e:?}"));
    let mut files = Assets::new(dir);
    let (mut low, st) = kiln_io::geo::lowered(&s, &mut files);
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    let plan = kiln_io::geo::relief_plan(&s, &low, &mut files);
    let did = kiln_io::geo::raised(&s, &mut low, &mut files);
    let why = |r: &[Raised]| -> Vec<_> { r.iter().map(|r| (r.obj.clone(), r.why, r.px)).collect() };
    assert_eq!(why(&plan), why(&did), "the reply says what is done");
    let o = low.objects.iter().find(|o| o.name == "a").expect("a");
    let ObjKind::Mesh(m) = &o.kind else { panic!() };
    let d = match low.mesh(m.mesh).expect("mesh").src.clone() {
        MeshSrc::Inline(d) => *d,
        MeshSrc::Prim(p) => kiln_io::prim::build(&p),
        _ => panic!(),
    };
    (low, did, d)
}

const MAT: &str = "mat M height_tex=\"grey.png\" relief=0.02\nmesh p plane size=2 mat=M\n";

fn heights(d: &MeshData) -> (f32, f32) {
    let z = d.prims[0].positions.iter().map(|p| p[2]);
    (z.clone().fold(f32::MAX, f32::min), z.fold(f32::MIN, f32::max))
}

#[test]
fn a_near_surface_gets_real_relief_and_keeps_its_normals() {
    let dir = dir("near");
    let (low, did, d) = run(&dir, &format!("{MAT}obj a mesh=p\ncam c pos=0,-1.5,1 rot=56.3,0,0\n"));
    // 0.02 of the two metres the picture covers
    assert!(did[0].why.is_none() && (did[0].deep - 0.04).abs() < 1e-5, "{did:?}");
    let (lo, hi) = heights(&d);
    assert!((hi - lo - 0.04).abs() < 1e-3, "{lo} {hi}");
    // most of it goes in: a label on it or a path over it stays in front
    assert!(lo < -0.03 && hi > 0.002, "{lo} {hi}");
    // the normal picture has the slopes; the mesh must not add them again
    assert!(d.prims[0].normals.iter().all(|n| n[2] > 0.9999));
    // edges of two to four pixels in and around the picture: under two triangles for each of its pixels
    assert!(did[0].tris > 5000 && did[0].tris < 2 * 960 * 540, "{did:?}");
    // the picture has done its work: nothing that draws knows the slot
    assert!(low.materials.iter().all(|m| m.tex(TexSlot::Height).is_none()));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn it_goes_only_where_it_is_seen() {
    let dir = dir("why");
    let cam = "cam c pos=0,-1.5,1 rot=56.3,0,0\n";
    for (src, why) in [
        (format!("{MAT}obj a mesh=p\ncam c pos=0,-60,10 rot=80.5,0,0\n"), "too far away or too shallow to see"),
        (format!("{MAT}obj a mesh=p pos=0,-9,0\n{cam}"), "the camera never looks there"),
        (format!("{}mesh q cube size=1 mat=M\nobj a mesh=q scale=2,2,0.03\n{cam}", MAT), "it is too thin"),
        (format!("{MAT}obj a mesh=p\n"), "no camera"),
        (MAT.replace("grey.png", "none.png") + "obj a mesh=p\n" + cam, "its height picture could not be read"),
    ] {
        let s = kiln_lang::parse(&src).unwrap_or_else(|e| panic!("{e:?}"));
        let mut files = Assets::new(&dir);
        let mut low = kiln_io::geo::lowered(&s, &mut files).0;
        let n = low.meshes.len();
        let did = kiln_io::geo::raised(&s, &mut low, &mut files);
        assert_eq!(did[0].why, Some(why), "{src}");
        assert_eq!(low.meshes.len(), n, "{src}");
    }
    // off, or with a relief of its own: nothing to say
    for src in [
        format!("{}obj a mesh=p\n{cam}", MAT.replace("0.02", "0")),
        format!("{MAT}obj a mesh=p disp=\"grey.png\" height=0.1\n{cam}"),
    ] {
        assert_eq!(run(&dir, &src).1, vec![], "{src}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn every_kind_of_png_gives_the_same_relief() {
    let dir = dir("kinds");
    let of = |f: &str| {
        let m = MAT.replace("grey.png", f);
        run(&dir, &format!("{m}obj a mesh=p\ncam c pos=0,-1.5,1 rot=56.3,0,0\n")).2
    };
    let grey = of("grey.png");
    for f in ["alpha.png", "rgb.png", "rgba.png"] {
        let d = of(f);
        let far = |(a, b): (&[f32; 3], &[f32; 3])| (a[2] - b[2]).abs() > 2e-4;
        let (p, q) = (&d.prims[0].positions, &grey.prims[0].positions);
        assert!(p.len() == q.len() && !p.iter().zip(q).any(far), "{f}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

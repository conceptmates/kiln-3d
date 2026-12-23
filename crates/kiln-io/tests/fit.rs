//! Pictures as large as the cameras of a take need them (`kiln_io::fit`).
use kiln_io::fit::{Fit, MOST};
use kiln_io::glb::Assets;
use std::path::PathBuf;

/// A folder with pictures of one colour: `<side>.png`, and five more of the largest.
fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kiln-fit-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let put = |f: String, n: u32| {
        let mut b = vec![];
        let mut e = png::Encoder::new(&mut b, n, n);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(png::BitDepth::One);
        let mut w = e.write_header().expect("png");
        w.write_image_data(&vec![0; (n * n / 8) as usize]).expect("png");
        drop(w);
        std::fs::write(dir.join(f), b).expect("write");
    };
    for n in [128, 1024, 4096] {
        put(format!("{n}.png"), n);
    }
    for n in ["a", "b", "c", "d", "e"] {
        put(format!("{n}.png"), 4096);
    }
    dir
}

/// What the scene `src` gets, by material: pixels wanted, longest side, and what the extras say.
fn run(name: &str, src: &str) -> Vec<(Fit, Option<u64>)> {
    let dir = dir(name);
    let s = kiln_lang::parse(&format!("render res=1000x500\n{src}")).unwrap_or_else(|e| panic!("{e:?}"));
    let mut files = Assets::new(&dir);
    let mut low = kiln_io::geo::lowered(&s, &mut files).0;
    let fits = kiln_io::fit::fit(&mut low, &mut files);
    std::fs::remove_dir_all(&dir).ok();
    let says = |f: &Fit| low.materials.iter().find(|m| m.name == f.mat).and_then(|m| m.extras.get(MOST)?.as_u64());
    fits.into_iter().map(|f| { let x = says(&f); (f, x) }).collect()
}

/// A wall of 2 x 2 metres with the whole picture on it, straight in front of a camera with 1000 pixels per metre at one metre.
fn wall(file: &str, cam: &str) -> String {
    format!("mat M base_tex=\"{file}\"\nmesh p plane size=2 mat=M\nobj a mesh=p rot=90,0,0\ncam C lens=36 sensor=36 rot=90,0,0 {cam}\n")
}

#[test]
fn near_is_large_and_far_is_small() {
    // 2 metres of picture at so many metres: 2000 / distance pixels
    for (cam, want, most) in [("pos=0,-1.25,0", 1600.0, 2048), ("pos=0,-0.8,0", 2500.0, 4096), ("pos=0,-2.2,0", 909.0, 1024), ("pos=0,-10,0", 200.0, 512), ("pos=0,-40,0", 50.0, 256)] {
        let (f, says) = run("near", &wall("4096.png", cam)).remove(0);
        assert!((f.want / want - 1.0).abs() < 0.12, "{cam}: {f:?}");
        assert_eq!((f.file, f.most, says), (4096, most, (most != 1024).then_some(u64::from(most))), "{cam}");
    }
    // never more than the file has, and nothing to do for a small one
    let (f, says) = run("file", &wall("1024.png", "pos=0,-0.5,0")).remove(0);
    assert_eq!((f.most, says), (1024, None));
    assert!(run("small", &wall("128.png", "pos=0,-0.5,0")).is_empty());
}

#[test]
fn the_whole_way_of_the_camera_counts() {
    let far = wall("4096.png", "pos=0,-10,0");
    let way = format!("timeline fps=24 frames=1..120\n{far}clip Main\ntrack Main C.pos linear 1:0,-10,0 60:0,-1.25,0 120:0,-10,0\n");
    let (f, _) = run("way", &way).remove(0);
    assert_eq!(f.most, 2048, "{f:?}");
    // what comes to the camera is seen as near
    let (f, _) = run("comes", &format!("timeline fps=24 frames=1..60\n{far}clip Main\ntrack Main a.pos linear 1:0,0,0 60:0,-8.75,0\n")).remove(0);
    assert_eq!(f.most, 2048, "{f:?}");
    // behind the camera it can be in a mirror: no more than usual, but no less
    let (f, says) = run("behind", &wall("4096.png", "pos=0,-0.8,0").replace("rot=90,0,0 pos", "rot=-90,0,0 pos")).remove(0);
    assert_eq!((f.most, says), (1024, None), "{f:?}");
}

#[test]
fn what_cannot_be_measured_is_not_made_smaller() {
    let far = wall("4096.png", "pos=0,-40,0");
    for more in ["obj b mesh=p pos=0,5,0\nbody b active", "obj b mesh=p hide=true"] {
        let (f, says) = run("lost", &format!("{far}{more}\n")).remove(0);
        assert_eq!((f.most, says), (1024, None), "{more}: {f:?}");
    }
    let bent = far.replace("mat M ", "mat M { base = image(base_tex, tex_uv + noise(pos, 4)*0.1).color } ");
    assert_eq!(run("bent", &bent).remove(0).0.most, 1024);
}

#[test]
fn all_together_stay_in_their_room() {
    // four walls that would each like 4096, 84 MB more than usual, the first seen nearest; and one that needs 2048
    let mut src = String::from("cam C lens=36 sensor=36 rot=90,0,0\n");
    for (m, y) in [("a", 0.6), ("b", 0.7), ("c", 0.8), ("d", 0.9), ("e", 1.05)] {
        src += &format!("mat {m} base_tex=\"{m}.png\"\nmesh p{m} plane size=2 mat={m}\nobj o{m} mesh=p{m} rot=90,0,0 pos=0,{y},0\n");
    }
    let all = run("room", &src);
    let most: Vec<u32> = all.iter().map(|x| x.0.most).collect();
    assert_eq!(most, [4096, 4096, 4096, 2048, 2048], "{all:?}");
}

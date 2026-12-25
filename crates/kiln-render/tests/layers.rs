//! Picture layers ([`Session::set_layers`]): the frame taken apart. Needs a GPU.
use kiln_render::{Assets, LayerPx, RenderRequest, Session, LAYERS};

const W: u32 = 160;
const H: u32 = 90;

/// A wall 7.5 m before the camera, a floor, a chair of two parts with one parent, and a lamp ball.
const SCENE: &str = "kiln 1\nscene s\ntimeline fps=24 frames=0..0\nrender res=160x90 view=Standard\nworld color=0.5,0.6,0.8 strength=0.5\n\
    mat Wall base=0.8,0.3,0.2 rough=0.9\nmat Floor base=0.3,0.3,0.32 rough=0.8\nmat Wood base=0.45,0.25,0.1 rough=0.6\nmat Seat base=0.1,0.3,0.6 rough=0.9\n\
    mat Bulb base=0,0,0 emit=1,0.7,0.3 emit_strength=4\nmesh box cube size=1\nmesh ball sphere r=0.3\n\
    obj Wall mesh=box pos=0,5,1.5 scale=6,1,3 mat=Wall\nobj Floor mesh=box pos=0,1,-0.5 scale=8,8,1 mat=Floor\n\
    obj Chair mesh=box pos=0,2,0.45 scale=1,0.6,0.08 mat=Seat\nobj Back mesh=box parent=Chair pos=0,0.45,8 scale=1,0.1,15 mat=Wood\n\
    obj Lamp mesh=ball pos=1.4,2.5,1.2 mat=Bulb\nlight Sun sun rot=50,0,30 strength=3\ncam Cam pos=0,-3,1.2 rot=90,0,0 lens=35\n";

fn session(text: &str) -> Option<Session> {
    match Session::new() {
        Ok(mut s) => {
            s.load(&kiln_lang::parse(text).unwrap(), &mut Assets::new(".")).unwrap();
            Some(s)
        }
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(e);
            None
        }
    }
}

fn color(s: &Session, n: &str) -> Vec<[f32; 4]> {
    match &s.layers().iter().find(|l| l.name == n).unwrap_or_else(|| panic!("no {n}")).px {
        LayerPx::Color(p) => p.to_vec(),
        LayerPx::Value(p) => p.iter().map(|v| [*v; 4]).collect(),
        LayerPx::Cover(_) => panic!("{n} is a cover"),
    }
}

fn near(a: [f32; 4], b: [f32; 3], by: f32) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= by)
}

#[test]
fn a_frame_comes_apart_and_together_again() {
    let Some(mut s) = session(SCENE) else { return };
    let at = |x: u32, y: u32| (y * W + x) as usize;
    let (wall, floor) = (at(40, 20), at(80, H - 4));
    for req in [RenderRequest::fast_final(W, H, 16), RenderRequest::pt(W, H, 32)] {
        let plain = { s.set_layers::<&str>(&[]).unwrap(); s.reset_history(); s.render(&req).unwrap().rgba };
        s.set_layers(&LAYERS).unwrap();
        s.reset_history();
        assert_eq!(s.render(&req).unwrap().rgba, plain, "layers change no picture");
        let (pic, z, n) = (color(&s, "picture"), color(&s, "depth"), color(&s, "normal"));
        assert!((z[wall][0] - 7.5).abs() < 1e-3, "{}", z[wall][0]);
        assert!(near(n[wall], [0.0, -1.0, 0.0], 1e-3) && near(n[floor], [0.0, 0.0, 1.0], 1e-3), "{:?} {:?}", n[wall], n[floor]);
        let (c, g, e, l) = (color(&s, "color"), color(&s, "glow"), color(&s, "sky"), color(&s, "light"));
        assert!(near(c[wall], [0.8, 0.3, 0.2], 0.01), "{:?}", c[wall]);
        let hot = g.iter().map(|p| p[0]).fold(0.0, f32::max);
        assert!((hot - 4.0).abs() < 0.05 && g[wall][0] < 1e-3, "{hot}");
        // the parts give the picture back; an edge may lose what is darker than its parts say
        let off: Vec<f32> = (0..pic.len()).map(|k| (0..3).map(|j| (c[k][j].max(0.02) * l[k][j] + g[k][j] + e[k][j] - pic[k][j]).abs()).fold(0.0, f32::max)).collect();
        assert!(off.iter().filter(|o| **o > 0.02).count() < off.len() / 200, "{}", off.iter().filter(|o| **o > 0.02).count());
        let sh = color(&s, "shadow");
        assert!(sh.iter().all(|p| (0.0..=1.0).contains(&p[0])) && sh.iter().any(|p| p[0] < 0.7) && sh[wall][0] > 0.95, "{:?}", sh[wall]);
    }
}

/// Of a pane of glass in exactly the plane of a wall's face the picture shows the wall, and so do its layers.
#[test]
fn glass_in_the_plane_of_a_wall_gives_way_in_the_layers_too() {
    let text = format!("{SCENE}mat Pane base=1,1,1 rough=0 ior=1.5 transmission=1\nobj Pane mesh=box mat=Pane pos=-1.8,4.75,1.6 rot=0,20,0 scale=1.4,0.5,1.4\n");
    let Some(mut s) = session(&text) else { return };
    let at = |x: u32, y: u32| (y * W + x) as usize;
    for req in [RenderRequest::fast_final(W, H, 16), RenderRequest::pt(W, H, 32)] {
        s.set_layers(&["picture", "color"]).unwrap();
        s.reset_history();
        s.render(&req).unwrap();
        let c = color(&s, "color");
        let odd = (14..32).flat_map(|y| (40..56).map(move |x| at(x, y))).filter(|k| !near(c[*k], [0.8, 0.3, 0.2], 0.01)).count();
        eprintln!("{:?}: {odd} pixels of the pane in the colour layer, {:?} in its middle", req.mode, c[at(48, 23)]);
        assert_eq!(odd, 0, "{:?}", req.mode);
    }
}

#[test]
fn masks_are_what_an_object_covers() {
    let Some(mut s) = session(SCENE) else { return };
    let mut req = RenderRequest::fast_final(W, H, 32);
    s.set_layers(&["object", "material", "mask:Chair", "mat:Wood"]).unwrap();
    s.render(&req).unwrap();
    let cover = |n: &str| match &s.layers().iter().find(|l| l.name == n).unwrap().px {
        LayerPx::Cover(c) => c.clone(),
        _ => panic!("{n}"),
    };
    let (own, group, mat) = (cover("object"), cover("group"), cover("material"));
    let sum = |v: Vec<f32>| v.iter().sum::<f32>();
    let (seat, back) = (sum(own.share(|n| n == "Chair")), sum(own.share(|n| n == "Back")));
    let all = sum(group.share(|n| n == "Chair"));
    assert!(seat > 50.0 && back > 200.0 && (seat + back - all).abs() < 0.1, "{seat} {back} {all}");
    assert_eq!(sum(group.share(|n| n == "Back")), 0.0);
    assert!((sum(mat.share(|n| n == "Wood")) - back).abs() < 0.1);
    let mask: Vec<f32> = color(&s, "mask:Chair").iter().map(|p| p[0]).collect();
    assert!((sum(mask.clone()) - all).abs() < 0.1);
    assert!((color(&s, "mat:Wood").iter().map(|p| p[0]).sum::<f32>() - back).abs() < 0.1);
    // the chair alone, glowing white in the dark: its light is what it covers
    let alone: String = SCENE
        .lines()
        .filter(|l| !["obj Wall", "obj Floor", "obj Lamp", "light"].iter().any(|k| l.starts_with(k)))
        .map(|l| match l {
            _ if l.starts_with("world") => "world color=0,0,0\n".into(),
            _ if l.starts_with("mat Wood") || l.starts_with("mat Seat") => format!("{} base=0,0,0 emit=1,1,1 emit_strength=1\n", &l[..8]),
            _ => format!("{l}\n"),
        })
        .collect();
    let Some(mut t) = session(&alone) else { return };
    t.set_layers(&["picture"]).unwrap();
    req.spp = 64;
    t.render(&req).unwrap();
    let light = color(&t, "picture");
    let d: Vec<f32> = mask.iter().zip(&light).map(|(m, p)| (m - p[0]).abs()).collect();
    let (mean, max) = (d.iter().sum::<f32>() / d.len() as f32, d.iter().copied().fold(0.0, f32::max));
    assert!(mean < 0.01 && max < 0.35, "mean {mean} max {max}");
}

#[test]
fn comp_lines_read_layers() {
    let text = format!("{SCENE}comp up exposure in=render ev=1\ncomp out mix in=render b=up fac=mask:Chair\n");
    let (Some(mut s), Some(mut t)) = (session(SCENE), session(&text)) else { return };
    let mean = |f: &[u8], m: &[f32], on: bool| {
        let v: Vec<f32> = f.chunks(4).zip(m).filter(|(_, m)| if on { **m > 0.99 } else { **m == 0.0 }).map(|(p, _)| f32::from(p[1])).collect();
        v.iter().sum::<f32>() / v.len() as f32
    };
    for req in [RenderRequest::fast_final(W, H, 16), RenderRequest::pt(W, H, 16)] {
        s.reset_history();
        let a = s.render(&req).unwrap().rgba;
        t.reset_history();
        let b = t.render(&req).unwrap().rgba;
        let m: Vec<f32> = color(&t, "mask:Chair").iter().map(|p| p[0]).collect();
        assert!((mean(&a, &m, false) - mean(&b, &m, false)).abs() < 0.5, "the rest stays");
        assert!(mean(&b, &m, true) > mean(&a, &m, true) * 1.2, "the chair is brighter");
    }
    let Some(mut u) = session(&format!("{SCENE}comp out mix in=render b=1 fac=mask:Nobody\n")) else { return };
    let e = u.render(&RenderRequest::fast(W, H)).unwrap_err().to_string();
    assert!(e.contains("no object 'Nobody'"), "{e}");
    assert!(u.set_layers(&["depht"]).is_err());
}

/// `transparent=true` with a floor that only catches shadows and a pillar that cuts out what is behind it.
#[test]
fn a_transparent_picture_keeps_its_alpha_and_the_catchers_shadow() {
    let text = "kiln 1\nscene s\ntimeline fps=24 frames=0..0\nrender res=160x90 view=Standard transparent=true\nworld color=0.5,0.6,0.8 strength=0.3\n\
        mat Red base=0.8,0.2,0.1\nmesh box cube size=1\nmesh floor plane size=12\nobj Floor mesh=floor mat=Red shadow_catcher=true\n\
        obj Box mesh=box pos=0,0,1.2 scale=0.8,0.8,0.8 mat=Red\nobj Pillar mesh=box pos=-1.6,-1,1 scale=0.3,0.3,2 mat=Red holdout=true\n\
        light Sun sun rot=0,0,0 strength=3 angle=1\ncam Cam pos=0,-6,3 rot=70,0,0 lens=35\n";
    let Some(mut s) = session(text) else { return };
    s.set_layers(&["picture", "shadow", "object"]).unwrap();
    for req in [RenderRequest::fast_final(W, H, 16), RenderRequest::pt(W, H, 32)] {
        s.reset_history();
        let rgba = s.render(&req).unwrap().rgba;
        let (pic, sh) = (color(&s, "picture"), color(&s, "shadow"));
        let far = pic.iter().zip(rgba.chunks(4)).map(|(p, a)| (p[3] - f32::from(a[3]) / 255.0).abs()).fold(0.0, f32::max);
        assert!(far < 0.01, "{:?}: the layer's alpha is the picture's, off by {far}", req.mode);
        let (sky, box_) = ((2 * W + 5) as usize, (H / 2 * W + W / 2) as usize);
        assert!(pic[sky][3] == 0.0 && sh[sky][0] == 1.0 && pic[box_][3] > 0.99, "{:?} {:?} {:?}", pic[sky], sh[sky], pic[box_]);
        // on the floor under the box the sun is gone, beside it nothing is
        let floor: Vec<usize> = (0..pic.len()).filter(|k| pic[*k][..3] == [0.0; 3] && pic[*k][3] > 0.5).collect();
        assert!(floor.len() > 50, "{} pixels in the shadow", floor.len());
        let dark = floor.iter().map(|k| sh[*k][0]).sum::<f32>() / floor.len() as f32;
        let side = sh[(H - 4) as usize * W as usize + 10][0];
        assert!(dark < 0.4 && side > 0.97, "{:?}: shadow {dark}, beside it {side}", req.mode);
        let LayerPx::Cover(c) = &s.layers().iter().find(|l| l.name == "object").unwrap().px else { panic!() };
        assert!(c.share(|n| n == "Box")[box_] > 0.99 && c.share(|n| n == "Floor" || n == "Pillar").iter().all(|v| *v == 0.0));
    }
}

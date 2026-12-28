//! `render far=`: where the picture stands, how much it slides, and what is in it.
use kiln_io::far::{self, Fill};
use kiln_io::glb::Assets;
use kiln_ir::{MeshSrc, ObjKind, Scene};
use kiln_mcp::{Config, Server};
use serde_json::json;

const SCENE: &str = "scene s
timeline fps=24 frames=0..24
render res=1000x500
mesh Box cube size=1
mesh Land plane size=2000
mat Grey base=0.5,0.5,0.5
obj Ground mesh=Land mat=Grey
obj Near mesh=Box mat=Grey pos=0,20,0.5
obj Far mesh=Box mat=Grey pos=0,900,0.5 scale=40
light Sun sun rot=50,0,30
cam C lens=36 pos=0,0,1 rot=90,0,0
clip c
track c C.pos linear 0:0,0,1 24:1,0,1
";

fn scene(more: &str) -> Scene {
    kiln_lang::parse(&format!("{SCENE}{more}")).unwrap()
}

fn plan(s: &Scene, far: f32) -> Result<far::Sheet, String> {
    let mut a = Assets::new(".");
    let m = far::Moves::new(s, &mut a);
    far::plan(s, &m, &(0..=24).collect::<Vec<_>>(), [1000, 500], far, &mut a)
}

#[test]
fn counts_the_slide_with_the_lens_and_finds_the_right_distance() {
    // a metre at 100 m is 10 pixels; the picture stands at 200 m, so what is there and what is endlessly far slide by half
    let f = plan(&scene(""), 100.0).unwrap();
    assert!((f.over - 5.0).abs() < 1e-3 && (f.step * 24.0 - f.over).abs() < 1e-2 && (f.need - 250.0).abs() < 0.1, "{f:?}");
    assert!((f.eye[0] - 0.5).abs() < 1e-6 && f.fwd[1] > 0.9999);
    // twice the lens, twice the slide
    let long = SCENE.replace("lens=36", "lens=72");
    assert!((plan(&kiln_lang::parse(&long).unwrap(), 100.0).unwrap().over - 10.0).abs() < 1e-3);
    let auto = plan(&scene(""), 0.0).unwrap();
    assert!(auto.over < far::SLIDE && auto.over > 1.9, "{auto:?}");
    // the picture holds what the camera sees from both ends of its way
    assert!(f.half[0] * f.at() >= 0.5 * f.at() + 0.5, "{f:?}");
    // a thing that moves stays in front of it
    let bird = scene("obj Bird mesh=Box mat=Grey pos=0,700,20\ntrack c Bird.pos linear 0:0,700,20 24:5,700,20\n");
    assert!(plan(&bird, 0.0).unwrap().at() > 700.0);
    let two = scene("cam D pos=0,0,3\nshot A frames=0..12 cam=C\nshot B frames=13..24 cam=D\n");
    assert!(plan(&two, 0.0).unwrap_err().contains("another camera"));
}

#[test]
fn cuts_the_ground_where_the_picture_begins() {
    let s = scene("");
    let f = plan(&s, 300.0).unwrap();
    let mut a = Assets::new(".");
    let m = far::Moves::new(&s, &mut a);
    let c = far::cut(&s, &m, &f, &mut a);
    assert!(c.lost.is_empty() && c.count == 2);
    let seen = |s: &Scene| -> Vec<String> { s.objects.iter().filter(|o| o.visible && o.camera && matches!(o.kind, ObjKind::Mesh(_))).map(|o| o.name.clone()).collect() };
    let (film, view) = (c.film(&f, "x.png", 2.0), c.view(&f, Fill::Open));
    assert_eq!(seen(&film), ["Ground", "Near", "Ground seam", "far picture"]);
    assert_eq!(seen(&view), ["Far", "Ground seam", "Ground far"]);
    // nothing of the ground is lost
    let (mut area, mut most) = (0.0, f32::MIN);
    for o in film.objects.iter().filter(|o| o.name.starts_with("Ground")) {
        let ObjKind::Mesh(mi) = &o.kind else { continue };
        let MeshSrc::Inline(d) = &film.mesh(mi.mesh).unwrap().src else { panic!("cut") };
        for t in d.prims[0].indices.chunks(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| d.prims[0].positions[i as usize]);
            area += 0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
            if o.name == "Ground" {
                most = most.max(a[1]).max(b[1]).max(c[1]);
            }
        }
    }
    assert!((area - 4e6).abs() < 40.0 && (most - 291.0).abs() < 0.1, "{area} {most}");
    // the camera of the picture looks where the film's does
    let cam = view.object(view.active_camera(7).unwrap()).unwrap();
    assert!((cam.xf.rot[0].to_degrees() - 90.0).abs() < 1e-3 && cam.xf.rot[2].abs() < 1e-4, "{:?}", cam.xf.rot);
}

#[test]
fn a_film_that_far_would_help_is_told_so_once() {
    let d = std::env::temp_dir().join(format!("kiln-far-hint-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let hills = "mesh wall cube size=1\nobj Hills mesh=wall pos=0,900,0 scale=3000,10,900\n";
    let hint = |scene: String, frames: &str| {
        std::fs::write(d.join("s.kiln"), scene).unwrap();
        let mut sv = Server::new(Config::stub(d.clone(), 0));
        sv.call("scene", &json!({"open": "s.kiln"}));
        let t = sv.call("render", &json!({"frames": frames, "out": "a.mp4"})).0;
        let t = t + &sv.call("wait", &json!({})).0;
        assert!(t.contains("a.mp4"), "{t}");
        assert!(t.matches("+ faster").count() < 2, "{t}");
        t.trim_end().ends_with("\n+ faster: render far=auto (far world stands still here)")
    };
    let pt = format!("kiln 1\n{SCENE}\n{hills}").replace("res=1000x500", "res=1000x500 mode=pt spp=1");
    assert!(hint(pt.clone(), "0..24"));
    for (what, scene, frames) in [
        ("fast without haze gains nothing", pt.replace("mode=pt", "mode=fast"), "0..24"),
        ("a few frames", pt.clone(), "0..9"),
        ("it is on", pt.replace("mode=pt", "mode=pt far=auto"), "0..24"),
        ("nothing is far", pt.replace("obj Hills", "#"), "0..24"),
        ("the hills move", format!("{pt}track c Hills.pos linear 0:0,900,0 24:50,900,0\n"), "0..24"),
        ("clouds go by", format!("{pt}world sky=true clouds=0.4\n"), "0..24"),
    ] {
        assert!(!hint(scene, frames), "{what}");
    }
    std::fs::remove_dir_all(d).ok();
}

#[test]
fn a_render_says_what_the_picture_does() {
    let d = std::env::temp_dir().join(format!("kiln-far-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("s.kiln"), format!("kiln 1\n{SCENE}").replace("res=1000x500", "res=1000x500 mode=fast far=100")).unwrap();
    let mut sv = Server::new(Config::stub(d.clone(), 0));
    sv.call("scene", &json!({"open": "s.kiln"}));
    let mut ask = |f: serde_json::Value| {
        let t = sv.call("render", &f).0;
        t + &sv.call("wait", &json!({})).0
    };
    let t = ask(json!({"frames": "0..24", "out": "a.mp4"}));
    assert!(t.contains("! far=100: it slides 5 px over the shot, 0.21 px a frame") && t.contains("far=250 or more"), "{t}");
    let t = ask(json!({"frames": "0..24", "out": "a.mp4", "layers": "depth"}));
    assert!(!t.contains("one picture of"), "{t}");
    std::fs::remove_dir_all(d).ok();
}

/// The fog before the picture is in it, unless it is another one along the way or an agent wants it alive.
#[test]
fn says_where_the_fog_before_the_picture_is() {
    let d = std::env::temp_dir().join(format!("kiln-far-fog-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let text = format!("kiln 1\n{SCENE}").replace("res=1000x500", "res=200x100 mode=fast far=100 WORD").replace("mesh Box", "world fog=0.001\nmesh Box");
    let mut sv = Server::new(Config::stub(d.clone(), 0));
    let mut ask = |word: &str, more: &str| {
        std::fs::write(d.join("s.kiln"), text.replace("WORD", word) + more).unwrap();
        sv.call("scene", &json!({"open": "s.kiln"}));
        let t = sv.call("render", &json!({"frames": "0..24", "out": "a.mp4"})).0;
        t + &sv.call("wait", &json!({})).0
    };
    assert!(ask("far_fog=still", "").contains("the fog before it is in the picture"));
    assert!(ask("far_fog=live", "").contains("drawn in every frame, as asked"));
    let t = ask("", "smoke Puff pos=0,5,0 radius=0.1 size=1,1,1\n");
    assert!(t.contains("drawn in every frame, smoke is before it"), "{t}");
    std::fs::remove_dir_all(d).ok();
    // looks: noise is not a difference, a beam that moves is one
    let look = |beam: usize| -> Vec<[f32; 4]> { (0..64 * 32).map(|i| [if i % 64 / 8 == beam { 0.6 } else { 0.5 } + 0.05 * (i % 2) as f32; 4]).collect() };
    let (a, b, c) = (look(1), look(1).into_iter().map(|p| p.map(|x| x + 0.002)).collect::<Vec<_>>(), look(5));
    let l = |px| far::Light { w: 64, h: 32, px };
    assert!(far::apart(&l(&a), &l(&b), 0.5) < 0.01);
    assert!(far::apart(&l(&a), &l(&c), 0.5) > 0.05);
}

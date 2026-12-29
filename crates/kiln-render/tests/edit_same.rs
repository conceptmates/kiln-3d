//! An edit done in place draws what a fresh load of the edited scene draws. Needs a GPU.
use kiln_ir::{Kind, Scene};
use kiln_render::{Assets, Mode, RenderRequest, Session};

const SCENE: &str = "kiln 1\nscene s\ntimeline fps=24 frames=1..5\nrender res=96x64 view=AgX exposure=0\n\
    world color=0.42,0.55,0.8 strength=0.35\nlight Sun sun strength=5 angle=2 rot=50,0,-60\nlight Lamp point power=60 pos=1,-1,2\n\
    mat Red base=0.7,0.1,0.05 rough=0.4\nmat Grey base=0.4,0.4,0.42 rough=0.6\nmat Gold base=0.9,0.6,0.2 metal=1 rough=0.3\n\
    mat Grass base=0.1,0.2,0.04\nmesh ground plane size=8\nmesh box cube size=0.8\nmesh ball sphere r=0.4\n\
    obj Ground mesh=ground mat=Grey\nobj Hub pos=0.2,0,0.4\nobj Box mesh=box mat=Red parent=Hub\nobj Box2 mesh=box pos=-1.4,0.6,0.4\n\
    obj Ball mesh=ball mat=Gold pos=1.1,0.2,0.4\nstrands Ground count=400 length=0.15 width=0.01 mat=Grass\ncam C pos=0,-5,1.8 rot=76,0,0 lens=35\n";

/// One test at a time on the card.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The same picture? `pt`: to the last bit. `fast` differs in a few values from itself while the card has other work
/// (measured on Metal: up to 10 of 24576 values, by up to 11; alone 100 of 100 are the same).
fn same(a: &[u8], b: &[u8], mode: Mode) -> bool {
    let off: Vec<u8> = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).filter(|d| *d > 0).collect();
    let few = if mode == Mode::Pt { 0 } else { 24 };
    a.len() == b.len() && off.len() <= few && off.iter().all(|d| *d <= 16)
}

fn edit(s: &mut Scene, how: &str) {
    let (what, name) = how.split_once(' ').unwrap();
    let id = s.find(if what == "paint" { Kind::Material } else { Kind::Object }, name).unwrap();
    let mut tx = s.begin();
    match what {
        "move" | "turn" | "grow" => {
            let mut xf = tx.object(id).unwrap().xf;
            match what {
                "move" => xf.pos = [xf.pos[0] + 0.3, xf.pos[1] - 0.2, xf.pos[2] + 0.1],
                "turn" => (xf.rot[0], xf.rot[2]) = (xf.rot[0] + 0.2, xf.rot[2] + 0.5),
                _ => xf.scale = [1.3, 0.9, 1.1],
            }
            tx.set_xf(id, xf).unwrap();
        }
        "hide" => tx.object(id).unwrap().visible = false,
        _ => {
            let m = tx.material(id).unwrap();
            (m.base, m.rough, m.metal) = ([0.1, 0.5, 0.7, 1.0], 0.55, 0.2);
        }
    }
    tx.commit().unwrap();
}

#[test]
fn an_edit_in_place_is_a_fresh_load() {
    let _alone = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let base = kiln_lang::parse(SCENE).unwrap();
    for req in [RenderRequest::fast_final(96, 64, 8), RenderRequest::pt(96, 64, 8)] {
        let mut wrong = vec![];
        for how in ["same -", "move Hub", "turn Box2", "grow Ball", "move Ground", "move C", "turn Sun", "move Lamp", "hide Ball", "paint Red", "paint Grey"] {
            let mut to = base.clone();
            if how != "same -" {
                edit(&mut to, how);
            }
            let mut assets = Assets::new(".");
            let id = s.load(&base, &mut assets).unwrap();
            s.set_frame(1).unwrap();
            let was = s.render(&req).unwrap().rgba;
            let r = s.apply(&to, &kiln_ir::diff(&base, &to), &mut assets).unwrap();
            assert!(!r.reloaded, "{how}: {r:?}");
            s.reset_history();
            s.set_frame(1).unwrap();
            let there = s.render(&req).unwrap().rgba;
            s.unload(id).unwrap();
            let id = s.load(&to, &mut Assets::new(".")).unwrap();
            s.set_frame(1).unwrap();
            let fresh = s.render(&req).unwrap().rgba;
            s.unload(id).unwrap();
            assert_eq!(same(&was, &fresh, req.mode), how == "same -", "{how}: does it show?");
            let off = there.iter().zip(&fresh).filter(|(a, b)| a != b).count();
            let most = there.iter().zip(&fresh).map(|(a, b)| a.abs_diff(*b)).max();
            if !same(&there, &fresh, req.mode) {
                wrong.push(format!("{how}: {off} values, up to {most:?}"));
            }
        }
        assert!(wrong.is_empty(), "{:?}: {wrong:#?}", req.mode);
    }
}

/// The sky is kept from load to load, but never for another one.
#[test]
fn a_kept_sky_is_the_right_one() {
    let _alone = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let req = RenderRequest::pt(96, 64, 4);
    let draw = |s: &mut Session, text: &str| {
        let id = s.load(&kiln_lang::parse(text).unwrap(), &mut Assets::new(".")).unwrap();
        s.set_frame(1).unwrap();
        s.reset_history();
        let p = s.render(&req).unwrap().rgba;
        s.unload(id).unwrap();
        p
    };
    let blue = draw(&mut s, SCENE);
    let mut seen = vec![blue.clone()];
    for world in ["color=0.42,0.55,0.8 strength=0.9", "color=0.8,0.3,0.2 strength=0.35", "strength=1 sky=true", "strength=1 sky=true sky_dust=4"] {
        let text = SCENE.replace("color=0.42,0.55,0.8 strength=0.35", world);
        let kept = draw(&mut s, &text);
        assert!(!seen.iter().any(|p| same(p, &kept, req.mode)), "{world}: does it show?");
        assert!(same(&kept, &draw(&mut s, &text), req.mode), "{world}: loaded again");
        assert!(same(&kept, &draw(&mut Session::new().unwrap(), &text), req.mode), "{world}: another session");
        seen.push(kept);
    }
    assert!(same(&blue, &draw(&mut s, SCENE), req.mode), "back to the first");
}

/// Cameras placed by a shot or a move, the sky of a sun and the shade of a copy (`vary=`): they follow the edit, and what does
/// not touch them stays on the card.
#[test]
fn what_is_worked_out_follows_the_edit() {
    let _alone = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let sky = SCENE.replace("color=0.42,0.55,0.8 strength=0.35", "strength=1 sky=true").replace("rot=50,0,-60", "rot=50,0,-60 sky=true");
    let clouds = sky.replace("strength=1 sky=true", "strength=1 sky=true clouds=0.5");
    let shot = SCENE.replace("cam C pos=0,-5,1.8 rot=76,0,0 lens=35", "cam C shot=medium of=Ball");
    let orbit = format!("{SCENE}move C orbit of=Ball by=60 frames=1..5\n");
    let copies = SCENE
        .replace("rough=0.4\n", "rough=0.4 vary=1\n")
        .replace("obj Box2 mesh=box", "obj Box3 mesh=box mat=Red pos=0.4,1.2,0.4\nobj Box2 mesh=box mat=Red");
    let req = RenderRequest::pt(96, 64, 4);
    let dir = std::env::temp_dir().join(format!("kiln-worked-out-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // the edit, and is the scene loaded again?
    for (text, how, again) in [
        (&sky, "turn Sun", false),
        (&sky, "move Hub", false),
        (&clouds, "turn Sun", true),
        (&shot, "move Ball", false),
        (&shot, "move Lamp", false),
        (&copies, "move Box2", false),
        (&orbit, "move Ball", true),
        (&orbit, "move Lamp", false),
        (&orbit, "paint Red", false),
    ] {
        let base = kiln_lang::parse(text).unwrap();
        let mut to = base.clone();
        edit(&mut to, how);
        let mut assets = Assets::new(&dir);
        let draw = |s: &mut Session| {
            s.reset_history();
            s.set_frame(4).unwrap();
            s.render(&req).unwrap().rgba
        };
        let id = s.load(&base, &mut assets).unwrap();
        let was = draw(&mut s);
        let r = s.apply(&to, &kiln_ir::diff(&base, &to), &mut assets).unwrap();
        assert_eq!(r.reloaded, again, "{how}: {r:?}");
        let there = draw(&mut s);
        s.unload(id).unwrap();
        let id = s.load(&to, &mut Assets::new(&dir)).unwrap();
        let fresh = draw(&mut s);
        s.unload(id).unwrap();
        assert!(!same(&was, &fresh, req.mode), "{how}: does it show?");
        assert!(same(&there, &fresh, req.mode), "{how}: not what a fresh load draws");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The light of the world (its colour or picture, how strong and how it is turned), one edit after the other in one session, with
/// others between: it is set in place while its picture stays as large and has a sun or none, as before.
#[test]
fn the_light_of_the_world_is_edited_in_place() {
    let _alone = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let dir = std::env::temp_dir().join(format!("kiln-world-edit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // blue above, `low` below, a bright patch at column `x` and a sun beside it
    let picture = |name: &str, w: u32, x: u32, low: [f32; 3], sun: f32| {
        let px = |i: u32| {
            let (u, v) = (i % w * 128 / w, i / w * 128 / w);
            match (u.abs_diff(x), v) {
                (0, 20) if sun > 0.0 => [sun, 0.9 * sun, 0.7 * sun],
                (0..12, 14..28) => [3.0, 1.6, 0.6],
                (_, 0..32) => [0.2, 0.35, 0.7],
                _ => low,
            }
        };
        let px: Vec<jolteon_ir::Vec3> = (0..w * w / 2).map(px).map(|p| jolteon_ir::Vec3::new(p[0], p[1], p[2])).collect();
        std::fs::write(dir.join(name), jolteon_cpu::env::encode_radiance_hdr(w, w / 2, &px)).unwrap();
    };
    picture("a.hdr", 128, 30, [0.1, 0.09, 0.05], 0.0);
    picture("b.hdr", 128, 90, [0.05, 0.3, 0.04], 0.0);
    picture("large.hdr", 256, 60, [0.3, 0.1, 0.04], 0.0);
    picture("sun.hdr", 256, 40, [0.1, 0.09, 0.05], 900.0);
    picture("other_sun.hdr", 256, 80, [0.1, 0.09, 0.05], 500.0);
    let world = "world color=0.42,0.55,0.8 strength=0.35";
    // the last word: is the scene loaded again?
    let chain = [
        ("colour and strength", world, "world color=0.8,0.4,0.2 strength=0.6", false),
        ("a lamp", "power=60 pos=1,-1,2", "power=90 pos=0.6,-1.2,2", false),
        ("a picture", "world color=0.8,0.4,0.2 strength=0.6", "world hdri=a.hdr strength=0.8", true),
        ("its strength and turn", "hdri=a.hdr strength=0.8", "hdri=a.hdr strength=0.5 rot=0,0,70", false),
        ("another picture", "hdri=a.hdr", "hdri=b.hdr", false),
        ("paint", "base=0.7,0.1,0.05", "base=0.1,0.6,0.3", false),
        ("a larger one", "hdri=b.hdr", "hdri=large.hdr", true),
        ("a sun", "hdri=large.hdr", "hdri=sun.hdr", true),
        ("another sun", "hdri=sun.hdr strength=0.5", "hdri=other_sun.hdr strength=0.7", false),
        ("the sun turns", "rot=0,0,70", "rot=0,0,200", false),
        ("the camera", "pos=0,-5,1.8", "pos=0.4,-5,1.8", false),
        ("fog", "strength=0.7", "strength=0.7 fog=0.03", true),
        ("the sun in fog", "rot=0,0,200", "rot=0,0,120", false),
    ];
    let mut wrong = vec![];
    for req in [RenderRequest::pt(96, 64, 4), RenderRequest::fast_final(96, 64, 4)] {
        let draw = |s: &mut Session| {
            s.set_frame(2).unwrap();
            s.reset_history();
            s.render(&req).unwrap().rgba
        };
        let mut text = SCENE.to_string();
        let mut at = kiln_lang::parse(&text).unwrap();
        let mut assets = Assets::new(&dir);
        let id = s.load(&at, &mut assets).unwrap();
        let mut was = draw(&mut s);
        for (how, a, b, again) in chain {
            assert_eq!(text.matches(a).count(), 1, "{how}");
            text = text.replace(a, b);
            let to = kiln_lang::parse(&text).unwrap();
            s.activate(id).unwrap();
            let r = s.apply(&to, &kiln_ir::diff(&at, &to), &mut assets).unwrap();
            at = to;
            if r.reloaded != again {
                wrong.push(format!("{how}: {r:?}"));
            }
            let there = draw(&mut s);
            // a session of its own: this one keeps the sky it was given
            let mut new = Session::new().unwrap();
            new.load(&at, &mut Assets::new(&dir)).unwrap();
            let fresh = draw(&mut new);
            if same(&was, &there, req.mode) {
                wrong.push(format!("{:?}, {how}: does not show", req.mode));
            }
            if !same(&there, &fresh, req.mode) {
                let off = there.iter().zip(&fresh).filter(|(a, b)| a != b).count();
                let most = there.iter().zip(&fresh).map(|(a, b)| a.abs_diff(*b)).max();
                wrong.push(format!("{:?}, {how}: {off} values, up to {most:?}", req.mode));
            }
            was = there;
        }
        s.unload(id).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The picture of a film for a frame, 128x64: a sky that gets brighter, a mark that wanders, dull ground.
fn film_picture(to: &std::path::Path, f: u8) {
    let px: Vec<u8> = (0..128 * 64u32)
        .flat_map(|i| match (i % 128, i / 128) {
            (x, y) if y < 32 && x / 16 == u32::from(f) => [230, 40, 30],
            (_, y) if y < 32 => [30 * f, 30 * f + 20, 90],
            _ => [90, 80, 70],
        })
        .collect();
    let mut e = png::Encoder::new(std::fs::File::create(to).unwrap(), 128, 64);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&px).unwrap();
}

/// A film around the scene (`world pano=p_####.png`): it runs on through an edit, and what changes the place itself is
/// what a fresh load draws.
#[test]
fn a_film_runs_on_through_an_edit() {
    let _alone = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let dir = std::env::temp_dir().join(format!("kiln-film-edit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for f in 1..=5 {
        film_picture(&dir.join(format!("p_{f:04}.png")), f);
        film_picture(&dir.join(format!("q_{f:04}.png")), 6 - f);
    }
    let world = "strength=1 pano=\"p_####.png\" ground=1.6";
    let text = SCENE.replace("color=0.42,0.55,0.8 strength=0.35", world).replace("strands Ground", "# strands Ground");
    let base = kiln_lang::parse(&text).unwrap();
    let again = |a: &str, b: &str| kiln_lang::parse(&text.replace(a, b)).unwrap();
    let moved = |how: &str| {
        let mut to = base.clone();
        edit(&mut to, how);
        to
    };
    let load = |s: &mut Session, scene: &Scene| s.load(scene, &mut Assets::new(&dir)).unwrap();
    for req in [RenderRequest::pt(96, 64, 4), RenderRequest::fast_final(96, 64, 4)] {
        let draw = |s: &mut Session, f: i64| {
            s.set_frame(f).unwrap();
            s.reset_history();
            s.render(&req).unwrap().rgba
        };
        for (how, to, stays) in [
            ("move Ball", moved("move Ball"), Some(true)),
            ("paint Red", moved("paint Red"), Some(true)),
            ("move C", moved("move C"), None),
            ("turn Sun", moved("turn Sun"), None),
            ("ground=", again("ground=1.6", "ground=1.1"), Some(false)),
            ("no ground=", again(" ground=1.6", ""), Some(false)),
            ("pano=", again("p_####", "q_####"), Some(false)),
        ] {
            let mut assets = Assets::new(&dir);
            let id = s.load(&base, &mut assets).unwrap();
            let was = [2, 3].map(|f| draw(&mut s, f));
            assert!(!same(&was[0], &was[1], req.mode), "the film runs");
            let r = s.apply(&to, &kiln_ir::diff(&base, &to), &mut assets).unwrap();
            assert!(stays.is_none_or(|x| x != r.reloaded), "{how}: {r:?}");
            assert!(assets.reel.is_none(), "{how}: a film is left over for the next scene");
            // the picture that is on, the next ones, and one before them
            let there = [3, 4, 5, 2].map(|f| draw(&mut s, f));
            s.unload(id).unwrap();
            let id = load(&mut s, &to);
            let fresh = [3, 4, 5, 2].map(|f| draw(&mut s, f));
            s.unload(id).unwrap();
            // f3 and f2; the third picture is the same in both films
            assert!(!same(&was[1], &fresh[0], req.mode) || !same(&was[0], &fresh[3], req.mode), "{how}: does it show?");
            for (i, f) in [3, 4, 5, 2].into_iter().enumerate() {
                assert!(same(&there[i], &fresh[i], req.mode), "{:?}, {how}: f{f} is not what a fresh load draws", req.mode);
            }
        }
    }
    // a picture of the film that is written again, and one that is added
    for (f, new) in [(3, false), (6, true)] {
        let mut assets = Assets::new(&dir);
        let mut longer = base.clone();
        longer.timeline.end = 8;
        let id = s.load(&longer, &mut assets).unwrap();
        s.unload(id).unwrap();
        assert!(assets.unchanged());
        let file = dir.join(format!("p_{f:04}.png"));
        assert_eq!(file.exists(), !new);
        std::fs::write(&file, "other").unwrap();
        assert!(!assets.unchanged(), "p_{f:04}.png");
        film_picture(&file, f);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Bodies that fall, particles, smoke, liquids and things made by code: an edit they do not feel stays on the card, any other is
/// what a fresh load draws.
#[test]
fn what_is_simulated_stays_when_the_edit_does_not_touch_it() {
    let _alone = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let dir = std::env::temp_dir().join(format!("kiln-sim-edit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let head = "kiln 1\nscene s\ntimeline fps=24 frames=1..8\nrender res=96x64 view=AgX exposure=0\nworld color=0.42,0.55,0.8 strength=0.35\n\
        light Sun sun strength=5 angle=2 rot=50,0,-60\nmat Red base=0.7,0.1,0.05 rough=0.4\nmat Grey base=0.4,0.4,0.42 rough=0.6\n\
        mesh ground plane size=8\nmesh box cube size=0.8\nmesh ball sphere r=0.4\nobj Ground mesh=ground mat=Grey\n\
        obj Far mesh=box mat=Red pos=-1.6,1.2,0.4\ncam C pos=0,-6,2 rot=74,0,0 lens=35\n";
    let body = "obj Ball mesh=ball mat=Grey pos=0.9,0,1.2\nbody Ground passive\nbody Ball active\n";
    let rain = "particles Rain pos=0.8,0,1.5 from=box area=1,1,0.2 rate=300 warm=0.5 life=1 vel=0,0,-2 draw=dot size=0.05 color=#5cf\n";
    let chips = "obj Chip mesh=box mat=Red pos=0,0,-5 scale=0.1,0.1,0.1\n\
        particles Bits pos=0.8,0,1 from=box area=1,1,1 rate=100 warm=0.5 life=1 vel=0,0,0.5 draw=inst inst=Chip size=1\n";
    let fire = "smoke Fire pos=0.8,0,0 fire=1 radius=0.25 detail=24 size=1,1,1.5 warm=0.5\n";
    let water = "mat Glass transmission=1 rough=0 ior=1.45\nobj Ball mesh=ball mat=Glass pos=0.9,0,0.4\n\
        liquid Milk pos=0.9,0,1.1 what=milk mat=Red pour=30 time=0,0.3 radius=0.12 drops=1500\n";
    let code = "code Set n=2 {\n  box(size=[0.3*n, 0.5, 1], pos=[0.9, 0, 0.5])\n}\n";
    let mut wrong = vec![];
    for (name, more, edits) in [
        ("body", body, &[("move Far", Some(true)), ("paint Red", Some(true)), ("move C", Some(true)), ("move Ball", Some(false))][..]),
        ("rain", rain, &[("move Far", Some(true)), ("move Rain", Some(false))]),
        ("chips", chips, &[("move Far", Some(true)), ("move Bits", None)]),
        ("fire", fire, &[("move Far", Some(true)), ("move Fire", None), ("move C", None)]),
        ("water", water, &[("move Far", Some(true)), ("paint Red", Some(true)), ("move Ball", Some(false)), ("move Milk", None), ("move C", None)]),
        ("code", code, &[("move Far", Some(true)), ("turn Sun", Some(true))]),
    ] {
        let base = kiln_lang::parse(&format!("{head}{more}")).unwrap();
        for req in [RenderRequest::pt(96, 64, 4), RenderRequest::fast_final(96, 64, 4)] {
            if name == "fire" && req.mode == Mode::Fast {
                continue; // smoke in fast is another picture each time, without any edit (measured on Metal: 28 of 40)
            }
            let draw = |s: &mut Session, f: i64| {
                s.set_frame(f).unwrap();
                s.reset_history();
                s.render(&req).unwrap().rgba
            };
            for &(how, stays) in edits {
                let mut to = base.clone();
                edit(&mut to, how);
                let mut assets = Assets::new(&dir);
                let id = s.load(&base, &mut assets).unwrap();
                let was = draw(&mut s, 5);
                let r = s.apply(&to, &kiln_ir::diff(&base, &to), &mut assets).unwrap();
                if stays.is_some_and(|x| x == r.reloaded) {
                    wrong.push(format!("{name}, {how}: {r:?}"));
                }
                let mut there = vec![draw(&mut s, 5), draw(&mut s, 7)];
                // and a second edit after it, which starts from what the first one left
                let mut to2 = to.clone();
                edit(&mut to2, "move Far");
                let r2 = s.apply(&to2, &kiln_ir::diff(&to, &to2), &mut assets).unwrap();
                if r2.reloaded {
                    wrong.push(format!("{name}, {how}, then move Far: {r2:?}"));
                }
                there.push(draw(&mut s, 5));
                s.unload(id).unwrap();
                let id = s.load(&to, &mut Assets::new(&dir)).unwrap();
                let mut fresh = vec![draw(&mut s, 5), draw(&mut s, 7)];
                s.unload(id).unwrap();
                let id = s.load(&to2, &mut Assets::new(&dir)).unwrap();
                fresh.push(draw(&mut s, 5));
                s.unload(id).unwrap();
                if same(&was, &fresh[0], req.mode) {
                    wrong.push(format!("{name}, {how}: does not show"));
                }
                for (i, (a, b)) in there.iter().zip(&fresh).enumerate() {
                    if !same(a, b, req.mode) {
                        let off = a.iter().zip(b).filter(|(a, b)| a != b).count();
                        let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
                        wrong.push(format!("{:?}, {name}, {how}, picture {i}: {off} values, up to {most:?}", req.mode));
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The light of a room (k132) follows edits that stay on the card: a wall that moves, a roof that opens, a lamp, a new colour,
/// other light outside.
#[test]
fn the_light_of_a_room_follows_the_edit() {
    let _alone = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let mut room = String::from(
        "kiln 1\nscene s\ntimeline fps=24 frames=1..5\nrender res=96x64 view=AgX exposure=0\nworld color=0.2,0.5,1 strength=1\n\
         mat Wall base=0.6,0.55,0.5 rough=0.9\nmat Red base=0.7,0.1,0.05 rough=0.5\nmesh box cube size=1\n\
         light Lamp point pos=0,0.4,1.9 power=60 radius=0.1\ncam C pos=0,-1.7,1.4 rot=85,0,0 lens=24\nobj Box mesh=box mat=Red pos=0.6,0.8,0.4 scale=0.8,0.8,0.8\n",
    );
    for (name, pos, scale) in [
        ("Floor", "0,0,-0.05", "4,4,0.1"),
        ("Roof", "0,0,2.65", "4,4,0.1"),
        ("Back", "0,2,1.3", "4,0.1,2.8"),
        ("Front", "0,-2,1.3", "4,0.1,2.8"),
        ("Left", "-2,0,1.3", "0.1,4,2.8"),
        ("Right", "2,-0.6,1.3", "0.1,2.8,2.8"),
    ] {
        room += &format!("obj {name} mesh=box mat=Wall pos={pos} scale={scale}\n");
    }
    let base = kiln_lang::parse(&room).unwrap();
    let req = RenderRequest::fast_final(96, 64, 8);
    let mut wrong = vec![];
    for how in ["same -", "move Right", "hide Roof", "move Lamp", "paint Wall", "move C", "world"] {
        let mut to = base.clone();
        if how == "world" {
            to = kiln_lang::parse(&room.replace("color=0.2,0.5,1 strength=1", "color=1,0.6,0.1 strength=3")).unwrap();
        } else if how != "same -" {
            edit(&mut to, how);
        }
        let mut assets = Assets::new(".");
        let id = s.load(&base, &mut assets).unwrap();
        s.set_frame(1).unwrap();
        s.render(&req).unwrap();
        let was = s.last_room().expect("a room");
        let r = s.apply(&to, &kiln_ir::diff(&base, &to), &mut assets).unwrap();
        assert!(!r.reloaded, "{how}: {r:?}");
        s.reset_history();
        s.set_frame(1).unwrap();
        let there = s.render(&req).unwrap().rgba;
        let kept = s.last_room();
        s.unload(id).unwrap();
        let id = s.load(&to, &mut Assets::new(".")).unwrap();
        s.set_frame(1).unwrap();
        let fresh = s.render(&req).unwrap().rgba;
        let new = s.last_room();
        s.unload(id).unwrap();
        eprintln!("{how}: open {:.3} -> {:?}, fresh {:?}", was.open, kept.map(|r| r.open), new.map(|r| r.open));
        assert_eq!(kept.map(|r| (r.at, r.open)), new.map(|r| (r.at, r.open)), "{how}");
        if !same(&there, &fresh, req.mode) {
            let off = there.iter().zip(&fresh).filter(|(a, b)| a != b).count();
            wrong.push(format!("{how}: {off} values, up to {:?}", there.iter().zip(&fresh).map(|(a, b)| a.abs_diff(*b)).max()));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Light, focus, lens and glow, one edit after the other in one session: nothing is loaded again, and after each edit the
/// picture is that of a fresh start.
#[test]
fn light_focus_and_glow_are_edited_in_place() {
    let _alone = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let first = SCENE.replace("light Lamp point power=60 pos=1,-1,2", "light Lamp point power=60 radius=0.1 pos=1,-1,2 parent=Hub\nlight Beam spot power=80 cone=50 pos=-1,-1,2.5\n\
        light Panel area power=40 size=0.8 pos=-0.5,-1.5,2 rot=30,0,0\nlight Pulse point power=20 pos=1.5,1,1.5")
        .replace("obj Hub", "mat Ember base=0.02,0.02,0.02 emit=#ff8844 emit_strength=2\nobj Coal mesh=ball mat=Ember pos=-0.5,-0.9,0.3 scale=0.6,0.6,0.6\nobj Hub")
        .replace("lens=35", "lens=35 fstop=0.4 focus=5")
        + "clip c\ntrack c Pulse.power linear 1:20 5:60\ntrack c Hub.pos linear 1:0.2,0,0.4 5:0.5,0,0.4\n";
    let foggy = first.replace("strength=0.35", "strength=0.35 fog=0.05");
    let chain = [
        ("power", "power=60 radius", "power=150 radius"),
        ("colour and radius", "power=150 radius=0.1", "power=150 color=#88ccff radius=0.3"),
        ("place and size", "size=0.8 pos=-0.5,-1.5,2", "size=1.6 pos=-0.8,-1.2,2.4"),
        ("sun", "strength=5 angle=2 rot=50,0,-60", "strength=3 angle=6 rot=40,0,-20"),
        ("cone", "cone=50", "cone=30 blend=0.6"),
        ("focus", "focus=5", "focus=3.6"),
        ("f-stop", "fstop=0.4", "fstop=1.2"),
        ("glow", "emit=#ff8844 emit_strength=2", "emit=#44ff88 emit_strength=5"),
        ("lens", "lens=35", "lens=50"),
        ("shift", "lens=50", "lens=50 shift=0.05,0.02"),
        ("camera", "pos=0,-5,1.8 rot=76,0,0", "pos=0.6,-5,2 rot=74,0,6"),
        ("no shadow", "cone=30", "cone=30 shadow=false"),
        ("a move of the hub", "obj Hub pos=0.2,0,0.4", "obj Hub pos=0.2,0,0.6"),
        ("the lamp with keys", "power=20 pos=1.5,1,1.5", "power=20 pos=1.2,0.6,1.8 color=#ffaa88"),
        ("no shift", " shift=0.05,0.02", ""),
    ];
    let mut wrong = vec![];
    for (name, text) in [("clear", &first), ("fog", &foggy)] {
        for req in [RenderRequest::pt(96, 64, 4), RenderRequest::fast_final(96, 64, 4)] {
            let draw = |s: &mut Session, f: i64| {
                s.set_frame(f).unwrap();
                s.reset_history();
                s.render(&req).unwrap().rgba
            };
            let mut text = text.clone();
            let mut at = kiln_lang::parse(&text).unwrap();
            let mut assets = Assets::new(".");
            let id = s.load(&at, &mut assets).unwrap();
            let mut was = draw(&mut s, 3);
            for (how, a, b) in chain {
                assert_eq!(text.matches(a).count(), 1, "{how}");
                text = text.replace(a, b);
                let to = kiln_lang::parse(&text).unwrap();
                s.activate(id).unwrap();
                let r = s.apply(&to, &kiln_ir::diff(&at, &to), &mut assets).unwrap();
                at = to;
                if r.reloaded {
                    wrong.push(format!("{name}, {how}: {r:?}"));
                }
                let there = [3, 5].map(|f| draw(&mut s, f));
                let new = s.load(&at, &mut Assets::new(".")).unwrap();
                let fresh = [3, 5].map(|f| draw(&mut s, f));
                s.unload(new).unwrap();
                if same(&was, &there[0], req.mode) && how != "a move of the hub" {
                    wrong.push(format!("{:?}, {name}, {how}: does not show", req.mode));
                }
                for (f, (a, b)) in there.iter().zip(&fresh).enumerate() {
                    if !same(a, b, req.mode) {
                        let off = a.iter().zip(b).filter(|(a, b)| a != b).count();
                        let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
                        wrong.push(format!("{:?}, {name}, {how}, picture {f}: {off} values, up to {most:?}", req.mode));
                    }
                }
                was = there[0].clone();
            }
            s.unload(id).unwrap();
        }
    }
    // these are loaded again
    let cut = first.replace("mesh=ground mat=Grey", "mesh=ground mat=Grey disp=bump").replace("mat Grey base=0.4,0.4,0.42 rough=0.6", "mat Grey { rough = 0.6; bump = noise(obj, 3)*0.05 }");
    for (how, text, a, b) in [
        ("a light goes out", &first, "power=60 radius", "power=0 radius"),
        ("another kind of light", &first, "light Beam spot power=80 cone=50", "light Beam point power=80"),
        ("the glow goes out", &first, "emit_strength=2", "emit_strength=0"),
        ("the lens of a scene with relief", &cut, "lens=35", "lens=60"),
        ("its camera moves", &cut, "pos=0,-5,1.8", "pos=0,-4,1.8"),
    ] {
        let (at, to) = (kiln_lang::parse(text).unwrap(), kiln_lang::parse(&text.replace(a, b)).unwrap());
        let mut assets = Assets::new(".");
        let id = s.load(&at, &mut assets).unwrap();
        let r = s.apply(&to, &kiln_ir::diff(&at, &to), &mut assets).unwrap();
        s.unload(id).unwrap();
        if !r.reloaded {
            wrong.push(format!("{how}: {r:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

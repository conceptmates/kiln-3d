//! Things that lie in exactly one place: a glass on a table, a label on a wall, a lamp set in a ceiling. A ray meets one of two such
//! surfaces only, either of them, so most scenes are compared with the same one a hair apart, the others by their colours (kiln patch
//! k188). Needs a Vulkan ray-query or Metal GPU; skips without one unless `KILN_REQUIRE_GPU=1`.
use kiln_render::{Assets, Denoise, RenderRequest, Session};

const W: u32 = 96;

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("KILN_REQUIRE_GPU=1 but {e}"),
        Err(e) => {
            kiln_skip::skip(e);
            None
        }
    }
}

fn fast() -> RenderRequest {
    RenderRequest::fast_final(W, W, 4)
}

fn pt(spp: u32) -> RenderRequest {
    RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(W, W, spp) }
}

/// Mean red, green and blue in the middle of the picture, and how many pixels there are far from it.
fn look(s: &mut Session, text: &str, req: &RenderRequest) -> ([f32; 3], usize) {
    let t = format!("kiln 1\nscene t\ntimeline fps=24 frames=0..0\nrender view=Standard\n{text}");
    let scene = kiln_lang::parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}"));
    let id = s.load(&scene, &mut Assets::new(".")).expect("load");
    let f = s.render_frame(0, req).expect("render").rgba;
    s.unload(id).expect("unload");
    let px: Vec<[f32; 3]> = (0..W * W)
        .filter(|i| (W * 2 / 5..W * 3 / 5).contains(&(i % W)) && (W * 2 / 5..W * 3 / 5).contains(&(i / W)))
        .map(|i| [0, 1, 2].map(|c| f32::from(f[i as usize * 4 + c])))
        .collect();
    let mean = [0, 1, 2].map(|c| px.iter().map(|p| p[c]).sum::<f32>() / px.len() as f32);
    let odd = px.iter().filter(|p| (0..3).any(|c| (p[c] - mean[c]).abs() > 60.0)).count();
    (mean, odd)
}

/// Whether two pictures look the same in the middle: `near` in steps of 0 to 255.
fn same(bad: &mut Vec<String>, name: String, a: ([f32; 3], usize), b: ([f32; 3], usize), near: f32) {
    eprintln!("{name}: {:.1?} and a hair apart {:.1?}, odd pixels {} and {}", a.0, b.0, a.1, b.1);
    if (0..3).any(|c| (a.0[c] - b.0[c]).abs() > near) || a.1 > b.1 + 4 {
        bad.push(format!("{name}: {:.1?} is not {:.1?}, or speckled ({} and {})", a.0, b.0, a.1, b.1));
    }
}

/// A block of glass on a dark table before a white world: where a ray met the glass in the place of the table it left the table behind.
/// A table that is one-sided (as those from a GLB are) and window glass are see-through things to the ray, the others solid ones. Glass by
/// a graph has no transmission among its constants, and `fast` must look through its far walls all the same.
#[test]
fn a_glass_on_a_table_shows_the_table() {
    let Some(mut s) = session() else { return };
    let mut bad = vec![];
    for (tilt, turn, side, pane) in [
        (0, 0, "", "transmission=1"),
        (30, 0, "", "transmission=1"),
        (30, 20, "", "transmission=1"),
        (30, 20, " cull=true", "transmission=1"),
        (30, 20, "", "transmission=1 shadow=clear"),
        (30, 20, "", "{ transmission = obj.x > -9 }"),
    ] {
        let scene = |z: f32| {
            let (graph, keys) = if pane.starts_with('{') { (pane, "") } else { ("", pane) };
            format!(
                "world color=1,1,1\nmat floor base=0.05,0.05,0.05 rough=1 specular=0{side}\nmat glass {graph} base=1,1,1 rough=0 ior=1.5 {keys}\n\
                 mesh f plane size=6\nmesh b cube size=1\nobj P rot=0,{tilt},0\nobj Floor parent=P mesh=f mat=floor pos=0,0,{z}\n\
                 obj Slab parent=P mesh=b mat=glass pos=0,0,0.25 scale=1,1,0.5 rot=0,0,{turn}\ncam C pos=0,0,3 rot=0,0,0 lens=60\n"
            )
        };
        // `fast` jumps to the far side of the block and looks from there, `pt` meets the table first: as with one a hair inside the block
        for (mode, req, z) in [("fast", fast(), -0.00004), ("pt", pt(64), 0.00004)] {
            let (on, over) = (look(&mut s, &scene(0.0), &req), look(&mut s, &scene(z), &req));
            assert!((30.0..120.0).contains(&over.0[0]), "{mode}: the table is not seen: {over:?}");
            same(&mut bad, format!("{mode}, tilted {tilt}, turned {turn}{side}, {pane}"), on, over, 5.0);
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// `fast` looks through a glass and three sheets of glass behind it to the floor, not to the white world: the far side of the glass
/// itself, which the ray meets first, does not count (k212).
#[test]
fn three_sheets_behind_a_glass_do_not_hide_the_floor() {
    let Some(mut s) = session() else { return };
    let mut bad = vec![];
    for (graph, keys) in [("", "transmission=1"), ("{ transmission = obj.x > -9 }", "")] {
        let scene = |sheets: i32| {
            let more: String = (1..=sheets).map(|i| format!("obj Sheet{i} mesh=f mat=sheet pos=0,0,{}\n", -0.2 * i as f32)).collect();
            format!(
                "world color=1,1,1\nmat floor base=0.05,0.05,0.05 rough=1 specular=0\nmat glass {graph} base=1,1,1 rough=0 ior=1.5 {keys}\n\
                 mat sheet base=1,1,1 rough=0 ior=1.5 transmission=1\nmesh f plane size=6\nmesh b cube size=1\nobj Floor mesh=f mat=floor pos=0,0,-1\n{more}\
                 obj Slab mesh=b mat=glass pos=0,0,0.25 scale=1,1,0.5\ncam C pos=0,0,3 rot=0,0,0 lens=60\n"
            )
        };
        let (with, none) = (look(&mut s, &scene(3), &fast()), look(&mut s, &scene(0), &fast()));
        assert!((30.0..120.0).contains(&none.0[0]), "the floor is not seen: {none:?}");
        same(&mut bad, format!("three sheets, {graph}{keys}"), with, none, 5.0);
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// What a graph paints solid on a glass shows through its glass part, here the red bottom of a block that is seen from above.
#[test]
fn what_a_graph_paints_on_a_glass_shows_through_it() {
    let Some(mut s) = session() else { return };
    let t = "world color=1,1,1\nmat m { transmission = obj.z > -0.24; base = obj.z > -0.24 ? #ffffff : #c00808 } rough=0 ior=1.5\n\
             mesh b cube size=1\nobj Slab mesh=b mat=m scale=1,1,0.5 rot=0,30,0\ncam C pos=0,0,3 rot=0,0,0 lens=60\n";
    for (mode, req) in [("fast", fast()), ("pt", pt(64))] {
        let ([r, g, b], odd) = look(&mut s, t, &req);
        eprintln!("{mode}: a red bottom through the glass {r:.1} {g:.1} {b:.1}, odd pixels {odd}");
        assert!(r > 1.5 * g && r > 1.5 * b, "{mode}: {r:.1} {g:.1} {b:.1}");
    }
}

/// A blended label right on a wall lies over it, also with a cut-out leaf in the scene and far from the middle of it.
#[test]
fn a_label_on_a_wall_lies_over_it() {
    let Some(mut s) = session() else { return };
    let mut bad = vec![];
    for (far, tilt) in [(0, 0), (400, 30)] {
        for z in ["0", "0.0001"] {
            for leaf in ["", "obj Leaf parent=P mesh=l mat=leaf pos=0.6,0,0.3\n"] {
                let t = format!(
                    "world color=1,1,1\nmesh w plane size=2\nmesh l plane size=0.8\nmat wall base=0.8,0.1,0.1 rough=1\nmat label base=0.1,0.1,0.8,0.98 rough=1 alpha=blend\n\
                     mat leaf base=0.2,0.5,0.1 alpha=mask\nobj P pos={far},{},50 rot=0,{tilt},0\nobj Wall parent=P mesh=w mat=wall\n\
                     obj Lab parent=P mesh=l mat=label rot=0,0,20 pos=0,0,{z}\n{leaf}cam C pos={far},{},52 rot=0,0,0 lens=40\n",
                    far * 3 / 4,
                    far * 3 / 4
                );
                let ([r, _, b], odd) = look(&mut s, &t, &fast());
                eprintln!("{far} m, {z} above, leaf {}: red {r:.1}, blue {b:.1}, odd pixels {odd}", !leaf.is_empty());
                if b < 200.0 || r > 130.0 || odd > 0 {
                    bad.push(format!("{far} m, {z} above, leaf {}: red {r:.1}, blue {b:.1}, odd pixels {odd}", !leaf.is_empty()));
                }
            }
        }
    }
    // a wall that blended things are drawn before as well: one-sided, or with soft particles in the scene
    for (what, wall, obj, more) in [
        ("one-sided wall", " cull=true", "", ""),
        ("wall without a shadow", "", " shadow=off", ""),
        ("one-sided wall, particles", " cull=true", "", DOTS),
        ("wall without a shadow, particles", "", " shadow=off", DOTS),
        ("particles", "", "", DOTS),
    ] {
        let t = format!(
            "world color=1,1,1\nmesh w plane size=2\nmesh l plane size=0.8\nmat wall base=0.8,0.1,0.1 rough=1{wall}\n\
             mat label base=0.1,0.1,0.8,0.98 rough=1 alpha=blend\nobj Wall mesh=w mat=wall{obj}\n\
             obj Lab mesh=l mat=label rot=0,0,20\n{more}cam C pos=0,0,2 rot=0,0,0 lens=40\n"
        );
        let ([r, _, b], odd) = look(&mut s, &t, &fast());
        eprintln!("{what}: red {r:.1}, blue {b:.1}, odd pixels {odd}");
        if b < 200.0 || r > 130.0 || odd > 0 {
            bad.push(format!("{what}: red {r:.1}, blue {b:.1}, odd pixels {odd}"));
        }
    }
    // The wall shows through a thin label and through the holes of a cut-out one, not the world behind it: a one-sided wall is a see-through
    // thing to the ray as its label is, so are two sheets of paper in one place.
    for (what, label) in [("a thin label", "base=0.1,0.1,0.8,0.5 rough=1 alpha=blend"), ("a label that is all holes", "base=0.1,0.1,0.8,0.2 rough=1 alpha=mask")] {
        for (wall, side) in [("a wall", ""), ("a one-sided wall", " cull=true"), ("a wall that blends", " alpha=blend")] {
            let scene = |z: f32| {
                format!(
                    "world color=1,1,1\nmesh w plane size=2\nmesh l plane size=0.8\nmat wall base=0.2,0.02,0.02 rough=1 specular=0{side}\nmat label {label}\n\
                     obj Wall mesh=w mat=wall\nobj Lab mesh=l mat=label rot=0,0,20 pos=0,0,{z}\ncam C pos=0,0,2 rot=0,0,0 lens=40\n"
                )
            };
            for (mode, req) in [("fast", fast()), ("pt", pt(256))] {
                let (on, over) = (look(&mut s, &scene(0.0), &req), look(&mut s, &scene(0.0005), &req));
                assert!(over.0[1] < 120.0, "{mode}: the world shows through {wall}: {over:?}");
                if mode == "pt" && label.contains("blend") {
                    // of a label in exactly the plane of its wall `pt` takes either of the two, but never the white world behind them
                    eprintln!("{what} on {wall}, pt: {:.1?} and a hair apart {:.1?}", on.0, over.0);
                    if on.0[1] > 120.0 {
                        bad.push(format!("{what} on {wall}, pt: {:.1?}", on.0));
                    }
                } else {
                    same(&mut bad, format!("{what} on {wall}, {mode}"), on, over, 8.0);
                }
            }
        }
    }
    assert!(bad.is_empty(), "the wall shows through its label, or the world through both: {bad:#?}");
}

/// Soft particles at the edge of the picture: with some in a scene its blended things are drawn in another way.
const DOTS: &str = "particles D pos=0.8,0,0.4 from=box area=0.1,0.1,0.1 burst=0:20 life=9 gravity=0 vel=0,0,0 draw=dot size=0.05 color=#5cf\n";

/// The ceiling a lamp is set in does not stop its light, neither for a blended card nor for what a ray that bounces finds.
#[test]
fn a_lamp_set_in_a_ceiling_shines() {
    let Some(mut s) = session() else { return };
    let mut bad = vec![];
    let card = |z: f32| {
        format!(
            "world color=0,0,0\nmat w base=0.6,0.6,0.6 rough=1 specular=0\nmat card base=0.6,0.6,0.6,0.98 rough=1 specular=0 alpha=blend\nmesh f plane size=4\n\
             mesh c plane size=0.8\nobj Floor mesh=f mat=w\nobj Ceil mesh=f mat=w pos=0,0,{z}\nobj Card mesh=c mat=card pos=0,0,0.01\n\
             light L area pos=0,0,2 size=0.5,0.5 power=20\ncam C pos=0,0,1.8 rot=0,0,0 lens=40\n"
        )
    };
    let (on, over) = (look(&mut s, &card(2.0), &fast()), look(&mut s, &card(2.001), &fast()));
    same(&mut bad, "a blended card under it, fast".into(), on, over, 4.0);
    for (what, mat, power) in [("a floor", "base=0.5,0.5,0.5 rough=1 specular=0", 8.0), ("a mirror", "base=1,1,1 metallic=1 rough=0", 0.5)] {
        let room = |z: f32| {
            format!(
                "world color=0,0,0\nmat w base=0.5,0.5,0.5 rough=1 specular=0\nmat m {mat}\nmesh f plane size=4\nobj Floor mesh=f mat=m\n\
                 obj Ceil mesh=f mat=w pos=0,0,{z}\nlight L area pos=0,0,1 size=1,1 power={power}\ncam C pos=0,0,0.9 rot=0,0,0 lens=40\n"
            )
        };
        let (on, over) = (look(&mut s, &room(1.0), &pt(256)), look(&mut s, &room(1.0005), &pt(256)));
        assert!((20.0..245.0).contains(&over.0[0]), "{what}: too dark or too bright to tell: {over:?}");
        same(&mut bad, format!("{what} under it, pt"), on, over, 1.5);
    }
    // rays of other kinds: through a sheet lit from behind (in `fast` it is patch k52 that lets the ceiling pass), into skin, past the blades of
    // a lawn (they let a share of the light by), through clear glass that lies in the lamp's plane itself
    let sheet = |z: f32| {
        format!(
            "world color=0,0,0\nmat w base=0.5,0.5,0.5 rough=1 specular=0\nmat m base=0.1,0.1,0.1 rough=1 specular=0 translucency=1 translucency_color=0.6,0.6,0.6\n\
             mesh f plane size=4\nobj Sheet mesh=f mat=m\nobj Ceil mesh=f mat=w pos=0,0,{z}\nlight L area pos=0,0,-0.3 rot=180,0,0 size=2,2 power=20\n\
             cam C pos=0,0,1 rot=0,0,0 lens=40\n"
        )
    };
    let skin = |z: f32| {
        format!(
            "world color=0,0,0\nmat w base=0.5,0.5,0.5 rough=1 specular=0\nmat m base=0.8,0.5,0.4 rough=1 specular=0 subsurface=1 subsurface_radius=0.02,0.01,0.005\n\
             mesh f plane size=4\nobj Floor mesh=f mat=m\nobj Ceil mesh=f mat=w pos=0,0,{z}\nlight L area pos=0,0,1 size=1,1 power=8\n\
             cam C pos=0,0,0.9 rot=0,0,0 lens=40\n"
        )
    };
    let lawn = |z: f32| {
        format!(
            "world color=0,0,0\nmat w base=0.5,0.5,0.5 rough=1 specular=0\nmat h base=0.7,0.6,0.5 rough=0.4\nmesh f plane size=4\nmesh g plane size=0.8\n\
             obj Floor mesh=g mat=w\nstrands Floor count=20000 length=0.05 width=0.004 mat=h\nobj Ceil mesh=f mat=w pos=0,0,{z}\n\
             light L area pos=0,0,1 size=0.5,0.5 power=20\ncam C pos=0,0,0.9 rot=0,0,0 lens=40\n"
        )
    };
    let pane = |z: f32| {
        format!(
            "world color=0,0,0\nmat w base=0.5,0.5,0.5 rough=1 specular=0\nmat p base=0.5,0.5,0.5 transmission=1 rough=0 shadow=clear\nmesh f plane size=4\n\
             obj Floor mesh=f mat=w\nobj Pane mesh=f mat=p pos=0,0,{z}\nlight L area pos=0,0,1 size=1,1 power=20\ncam C pos=0,0,0.9 rot=0,0,0 lens=40\n"
        )
    };
    for (what, req, on, over, near) in [
        // the lamp is near and wide: light that comes at a slant went too far, light from right behind did not
        ("a sheet lit from behind, pt", pt(256), sheet(-0.3), sheet(-0.3005), 1.5),
        ("a sheet lit from behind, fast", fast(), sheet(-0.3), sheet(-0.3005), 4.0),
        ("skin, fast", fast(), skin(1.0), skin(1.001), 4.0),
        ("a lawn, fast", fast(), lawn(1.0), lawn(1.001), 4.0),
        ("clear glass in its plane, fast", fast(), pane(1.0), pane(1.001), 4.0),
    ] {
        let (on, over) = (look(&mut s, &on, &req), look(&mut s, &over, &req));
        assert!((20.0..245.0).contains(&over.0[0]), "{what}: too dark or too bright to tell: {over:?}");
        same(&mut bad, what.into(), on, over, near);
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Light through a pane of clear red glass with a picture right on it is red, although the two are met as good as together; also with more
/// leaves before the pane than the walk through clear glass takes steps (16).
#[test]
fn clear_glass_close_behind_a_picture_keeps_its_tint() {
    let Some(mut s) = session() else { return };
    let mut bad = vec![];
    // `fast`: a blended thing throws a shadow from half its strength on
    for (mode, req, alpha) in [("fast", fast(), 0.3), ("pt", pt(256), 0.6)] {
        let mut scene = |z: f32| {
            let t = format!(
                "world color=0,0,0\nmat w base=0.8,0.8,0.8 rough=1 specular=0\nmat pane base=1,0.1,0.1 transmission=1 rough=0 shadow=clear\n\
                 mat decal base=0.5,0.5,0.5,{alpha} rough=1 alpha=blend\nmesh m plane size=4\nobj Floor mesh=m mat=w\nobj Pane mesh=m mat=pane pos=0,0,1\n\
                 obj Decal mesh=m mat=decal pos=0,0,{z} rot=0,0,20\nlight s sun rot=0,0,0 strength=2 angle=0.5\ncam C pos=0,0,0.9 rot=0,0,0 lens=60\n"
            );
            look(&mut s, &t, &req)
        };
        // a tenth of a mm was always fine
        let over = scene(0.9999);
        assert!(over.0[0] > 60.0 && over.0[0] > 1.3 * over.0[1], "{mode}: no red light comes through: {over:?}");
        for z in [0.9999995, 1.0] {
            same(&mut bad, format!("{mode}, picture at {z}"), scene(z), over, 6.0);
        }
    }
    for (mode, req) in [("fast", fast()), ("pt", pt(64))] {
        let mut scene = |leaves: u32| {
            let cards: String = (0..leaves).map(|i| format!("obj Leaf{i} mesh=m mat=leaf pos=0,0,{}\n", 0.95 + 0.002 * i as f32)).collect();
            let t = format!(
                "world color=0,0,0\nmat w base=0.8,0.8,0.8 rough=1 specular=0\nmat pane base=1,0.1,0.1 transmission=1 rough=0 shadow=clear\n\
                 mat leaf base=0.2,0.5,0.1,0.2 alpha=mask\nmesh m plane size=4\nobj Floor mesh=m mat=w\nobj Pane mesh=m mat=pane pos=0,0,1\n{cards}\
                 light s sun rot=0,0,0 strength=2 angle=0.5\ncam C pos=0,0,0.9 rot=0,0,0 lens=60\n"
            );
            look(&mut s, &t, &req)
        };
        let none = scene(0);
        assert!(none.0[0] > 60.0 && none.0[0] > 1.3 * none.0[1], "{mode}: no red light comes through: {none:?}");
        same(&mut bad, format!("{mode}, 20 leaves of holes before the pane"), scene(20), none, 6.0);
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

//! Strands (`strands <obj> ...`): fur, hair and grass. Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`);
//! run it alone on the graphics card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 96;

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            None
        }
    }
}

/// A square of skin seen from above, standard colours.
fn load(s: &mut Session, world: f32, rest: &str) {
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=1..10\nrender res={N}x{N} view=Standard\nworld color=1,1,1 strength={world}\n\
         mesh skin plane size=1\ncam C pos=0,0,4 rot=0,0,0 lens=100\n{rest}\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
}

/// Mean linear colour of the middle square, `r` pixels to every side.
fn mean(f: &Frame, n: u32, r: u32) -> [f64; 3] {
    let mut c = [0.0; 3];
    for y in n / 2 - r..n / 2 + r {
        for x in n / 2 - r..n / 2 + r {
            for (k, c) in c.iter_mut().enumerate() {
                let v = f64::from(f.rgba[((y * n + x) * 4) as usize + k]) / 255.0;
                *c += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            }
        }
    }
    c.map(|c| c / f64::from(4 * r * r))
}

fn modes(n: u32) -> [(&'static str, RenderRequest); 2] {
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(n, n, 128) };
    [("pt", pt), ("fast", RenderRequest::fast_final(n, n, 16))]
}

const FUR: &str = "strands Skin count=40000 length=0.12 width=0.002 mat=fur";

#[test]
fn white_hair_sends_back_all_light() {
    let Some(mut s) = session() else { return };
    // Under an even white sky nothing that keeps all light can be seen. (Dense fur seen from its tips loses some at
    // Blender's bounce limits: Cycles 5.2 shows 0.282 for the last one.)
    for (count, pt_least, fast_least) in [(1000, 0.485, 0.45), (5000, 0.485, 0.41), (40000, 0.255, 0.2)] {
        for ((mode, req), least) in modes(N).into_iter().zip([pt_least, fast_least]) {
            load(&mut s, 0.5, &format!("mat skin base=1,1,1 rough=1 specular=0\nmat fur base=1,1,1 rough=0.3\nobj Skin mesh=skin mat=skin\nstrands Skin count={count} length=0.12 width=0.002 mat=fur"));
            let c = mean(&s.render(&req).unwrap(), N, 16)[1];
            eprintln!("{mode}: {count} white hairs {c:.4} under a sky of 0.5");
            assert!(c > least && c < 0.515, "{mode} {count}: {c}");
        }
    }
}

#[test]
fn fur_in_pt_is_as_bright_as_in_cycles() {
    let Some(mut s) = session() else { return };
    let [(_, req), _] = modes(N);
    let req = RenderRequest { spp: 512, ..req };
    // Cycles, 4096 samples. Seen from the tips of the hairs, light must turn round in the fur: with sampled directions
    // that do not follow the weights of the BSDF this is 25 to 35 % too dark, while white hair still sends back all light.
    for (name, world, light, cycles) in [
        ("sky", 0.5, "", [0.0418, 0.0281, 0.0155]),
        ("sun", 0.0, "light L sun strength=3 rot=30,0,20", [0.0763, 0.0510, 0.0272]),
    ] {
        load(&mut s, world, &format!("mat skin base=0,0,0 rough=1 specular=0\nmat fur base=0.6,0.35,0.2 rough=0.35\nobj Skin mesh=skin mat=skin\n{light}\n{FUR}"));
        let c = mean(&s.render(&req).unwrap(), N, 16);
        eprintln!("{name}: {c:.4?}, Cycles {cycles:?}");
        for k in 0..3 {
            assert!((c[k] / cycles[k] - 1.0).abs() < 0.12, "{name}: {c:?}, Cycles {cycles:?}");
        }
    }
}

/// A stretched object does not stretch the width of its hairs (Blender's rule).
/// `specular` of a hair's material scales its white shine and nothing else: 1 is the hair of Blender, 0 has no shine.
#[test]
fn specular_scales_the_white_shine_of_hair() {
    let Some(mut s) = session() else { return };
    for (mode, req) in modes(N) {
        let mut fur = |base: &str, spec: &str, world: f32, light: &str| {
            load(
                &mut s,
                world,
                &format!(
                    "mat skin base=0,0,0 rough=1 specular=0\nmat fur base={base} rough=0.35 {spec}\n\
                     obj Skin mesh=skin mat=skin\n{light}\n{FUR} lean=3,0,0"
                ),
            );
            s.render(&req).unwrap()
        };
        // the fur lies down, across the sun: along a hair that stands up nothing shines into the eye above it
        let sun = "light L sun strength=12 rot=30,0,0";
        let said = fur("0.6,0.35,0.2", "", 0.0, sun);
        assert!(said.rgba == fur("0.6,0.35,0.2", "specular=1", 0.0, sun).rgba, "{mode}: 1 is what a hair has without the word");
        // black hair takes all light that goes into it: what is seen of it is the white shine alone
        let mut black = |spec: &str| mean(&fur("0,0,0", spec, 0.0, sun), N, 32);
        let (one, half, none) = (black("specular=1"), black("specular=0.5"), black("specular=0"));
        eprintln!("{mode}: black hair with specular 1 {one:.4?}, 0.5 {half:.4?}, 0 {none:.4?}");
        assert!(one[1] > 0.02, "{mode}: black hair shines in the sun ({one:?})");
        assert!((half[1] / one[1] - 0.5).abs() < 0.08, "{mode}: half the number is half the shine ({half:?} of {one:?})");
        assert!(none[1] < 0.02 * one[1], "{mode}: no shine is left ({none:?} of {one:?})");
        // white hair gives back all light with 1, and no more than that with any number
        let white = mean(&fur("1,1,1", "specular=4", 0.5, ""), N, 32)[1];
        assert!(white < 0.515, "{mode}: white hair gives back {white} of a sky of 0.5");
    }
}

#[test]
fn hairs_keep_their_width_on_a_stretched_body() {
    let Some(mut s) = session() else { return };
    let look = "mat skin base=0.8,0.8,0.8 rough=1 specular=0\nmat fur base=0.02,0.02,0.02 rough=0.5\n";
    let hair = "strands Skin count=6000 length=0.1 width=0.004 droop=0.6 mat=fur";
    for (mode, req) in modes(N) {
        let [a, b] = [("skin", "1,1,1"), ("large", "0.5,0.5,8")].map(|(mesh, scale)| {
            load(&mut s, 0.5, &format!("mesh large plane size=2\n{look}obj Skin mesh={mesh} mat=skin scale={scale}\n{hair}"));
            mean(&s.render(&req).unwrap(), N, 24)[1]
        });
        eprintln!("{mode}: {a:.4} on a plain body, {b:.4} on a stretched one");
        assert!((a / b - 1.0).abs() < 0.05, "{mode}: {a} {b}");
    }
}

#[test]
fn fur_takes_the_colour_of_its_material() {
    let Some(mut s) = session() else { return };
    let mut got = vec![];
    for (mode, req) in modes(N) {
        load(&mut s, 0.3, &format!("mat skin base=0.5,0.5,0.5 rough=1\nmat fur base=0.6,0.25,0.08 rough=0.3\nobj Skin mesh=skin mat=skin\nlight L sun strength=2 rot=35,0,20\n{FUR}"));
        let c = mean(&s.render(&req).unwrap(), N, 16);
        eprintln!("{mode}: red fur {c:.3?}");
        assert!(c[0] > 1.3 * c[1] && c[1] > 1.2 * c[2], "{mode}: {c:?}");
        got.push(c);
    }
    let r = got[1][0] / got[0][0];
    assert!(r > 0.6 && r < 1.6, "fast {:?} next to pt {:?}", got[1], got[0]);
}

#[test]
fn small_pictures_keep_the_brightness_of_large_ones() {
    let Some(mut s) = session() else { return };
    // black hairs over a white floor: how much of the floor they hide must not change with the resolution
    let scene = "mat skin base=1,1,1 rough=1 specular=0\nmat fur base=0.001,0.001,0.001 rough=0.6 specular=0\nobj Skin mesh=skin mat=skin\nstrands Skin count=6000 length=0.1 width=0.0008 mat=fur spread=1";
    for big in modes(4 * N).into_iter().zip(modes(N)) {
        let ((mode, a), (_, b)) = big;
        load(&mut s, 0.5, scene);
        let (a, b) = (mean(&s.render(&a).unwrap(), 4 * N, 64)[1], mean(&s.render(&b).unwrap(), N, 16)[1]);
        eprintln!("{mode}: {a:.4} at {} px, {b:.4} at {N} px", 4 * N);
        assert!(a < 0.47 && (b / a - 1.0).abs() < 0.08, "{mode}: {a} vs {b}");
    }
}

#[test]
fn fur_moves_with_its_body_and_is_the_same_every_time() {
    let [_, (_, req)] = modes(N);
    let run = || -> Option<[Frame; 2]> {
        let mut s = session()?;
        load(&mut s, 0.5, &format!("mat skin base=0.02,0.02,0.02 rough=1\nmat fur base=0.9,0.9,0.9 rough=0.4\nobj Skin mesh=skin mat=skin\nclip move\ntrack move Skin.pos linear 1:-0.9,0,0 10:0.9,0,0\n{FUR}"));
        Some([1, 10].map(|i| {
            s.set_frame(i).unwrap();
            s.render(&req).unwrap()
        }))
    };
    let (Some(a), Some(b)) = (run(), run()) else { return };
    // The fur is darker than the sky: it is on the side of the picture that gives less light.
    let half = |f: &Frame, x0: u32| (0..N).flat_map(|y| (x0..x0 + N / 2).map(move |x| (y, x))).map(|(y, x)| u64::from(f.rgba[((y * N + x) * 4) as usize])).sum::<u64>();
    let [(l1, r1), (l2, r2)] = [&a[0], &a[1]].map(|f| (half(f, 0), half(f, N / 2)));
    eprintln!("left/right brightness: frame 1 {l1}/{r1}, frame 10 {l2}/{r2}");
    assert!(r1 > l1 + l1 / 20 && l2 > r2 + r2 / 20, "{l1} {r1} {l2} {r2}");
    assert!(a[0].rgba == b[0].rgba && a[1].rgba == b[1].rgba, "the same frame in a new session");
}

/// The body or its parent hidden when the shot loads: no fur, no error. Shown again, the fur is back.
#[test]
fn hidden_bodies_have_no_fur() {
    let Some(mut s) = session() else { return };
    let look = "mat skin base=0.8,0.8,0.8 rough=1 specular=0\nmat fur base=0.02,0.02,0.02 rough=0.5\n\
                mesh wall plane size=3\nobj Wall mesh=wall mat=skin pos=0,0,-0.5";
    for (mode, req) in modes(N) {
        let [bare, hidden, shown] = [
            look.to_string(),
            format!("{look}\nobj Skin mesh=skin mat=skin hide=true\n{FUR}"),
            format!("{look}\nobj Skin mesh=skin mat=skin\n{FUR}"),
        ]
        .map(|rest| {
            load(&mut s, 0.5, &rest);
            mean(&s.render(&req).unwrap(), N, 24)[1]
        });
        eprintln!("{mode}: {bare:.4} without the body, {hidden:.4} with it hidden, {shown:.4} with it shown");
        assert!((hidden - bare).abs() < 0.01 && shown < 0.7 * bare, "{mode}: {bare} {hidden} {shown}");
    }
}

/// A body handed on already posed (Kiln's rigs) with its shape at rest: the picture of the same body turned as an object,
/// also where the strands stand in one patch.
#[test]
fn a_posed_body_has_the_fur_it_has_at_rest() {
    let Some(mut s) = session() else { return };
    let text = |rot: f32| {
        format!(
            "kiln 1\nscene t\ntimeline fps=24 frames=1..10\nrender res={N}x{N} view=Standard\nworld color=1,1,1 strength=0.5\n\
             mesh skin plane size=1\nmat skin base=0.8,0.8,0.8 rough=1 specular=0\nmat fur base=0.02,0.02,0.02 rough=0.5\n\
             obj Skin mesh=skin mat=skin rot={rot},0,0\nstrands Skin count=20000 length=0.1 width=0.004 near=0,0.3,0,0.3 mat=fur\n\
             cam C pos=0,0,4 rot=0,0,0 lens=100\n"
        )
    };
    let turned = kiln_lang::parse(&text(50.0)).unwrap();
    let mut posed = kiln_lang::parse(&text(0.0)).unwrap();
    let kiln_ir::MeshSrc::Prim(p) = &posed.meshes[0].src else { panic!() };
    let mut d = kiln_io::prim::build(p);
    let rest = d.prims.iter().map(|p| kiln_ir::strands::Rest { positions: p.positions.clone(), normals: p.normals.clone() });
    posed.objects[0].strands[0].rest = rest.map(std::sync::Arc::new).collect();
    let (sin, cos) = 50f32.to_radians().sin_cos();
    for p in &mut d.prims {
        for v in p.positions.iter_mut().chain(&mut p.normals) {
            *v = [v[0], cos * v[1] - sin * v[2], sin * v[1] + cos * v[2]];
        }
    }
    posed.meshes[0].src = kiln_ir::MeshSrc::Inline(Box::new(d));
    for (mode, req) in modes(N) {
        let [a, b] = [&turned, &posed].map(|scene| {
            let id = s.load(scene, &mut Assets::new(".")).unwrap();
            assert!(s.shot_info(id).unwrap().warnings.is_empty(), "{:?}", s.shot_info(id).unwrap().warnings);
            s.render(&req).unwrap().rgba
        });
        let off = a.iter().zip(&b).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / a.len() as f64;
        let dark = a.as_chunks::<4>().0.iter().filter(|p| p[1] < 90).count();
        eprintln!("{mode}: {off:.3} levels of 255 apart, {dark} pixels of fur");
        assert!(off < 1.0 && dark > 150, "{mode}: {off} {dark}");
    }
}

/// How much brighter `b` is, in steps of 255, and the largest step between the means of 8 x 8 pixels. Another tree for the
/// rays gives other noise in dense fur, on Apple's cards more than on others: single pixels say nothing.
fn apart(a: &[u8], b: &[u8]) -> (f64, f64) {
    let block = |v: &[u8], x: u32, y: u32, c: u32| {
        (0..64)
            .map(|i| f64::from(v[(((y + i / 8) * N + x + i % 8) * 4 + c) as usize]))
            .sum::<f64>()
            / 64.0
    };
    let (mut shift, mut worst, mut n) = (0.0, 0.0f64, 0.0);
    for (x, y) in (0..N / 8).flat_map(|y| (0..N / 8).map(move |x| (x * 8, y * 8))) {
        for c in 0..3 {
            let d = block(b, x, y, c) - block(a, x, y, c);
            (shift, worst, n) = (shift + d, worst.max(d.abs()), n + 1.0);
        }
    }
    (shift / n, worst)
}

/// A render that draws only some frames leaves most strands out that none of them shows, and nobody sees it: the others keep
/// their places and turns, and a few wide ones stand for those that went.
#[test]
fn strands_in_no_picture_are_thinned_out() {
    let Some(mut s) = session() else { return };
    let look = "mat skin base=0.3,0.3,0.3 rough=1\nmat fur base=0.6,0.35,0.2 rough=0.35\nlight L sun strength=3 rot=50,0,20\n\
                obj Skin mesh=skin mat=skin\nstrands Skin count=120000 length=0.12 width=0.004 mat=fur\n\
                mat light base=0.9,0.9,0.9 rough=0.35\nstrands Skin count=3000 length=0.16 width=0.01 mat=light\n\
                clip go\ntrack go C.pos linear 1:-1,0,4 10:1,0,4";
    let light = "strands Skin count=3000 length=0.16 width=0.01 mat=light\n";
    let mirror = "\nmat glass base=1,1,1 metal=1 rough=0.02\nmesh pane plane size=1\nobj Pane mesh=pane mat=glass pos=0.4,0,0.6 rot=20,0,0";
    for (mode, req) in modes(N) {
        let mut draw = |rest: &str, only: Option<Vec<i64>>, frame: i64| {
            let (look, rest) = if rest == "bald" {
                (look.replace(light, ""), "")
            } else {
                (look.to_string(), rest)
            };
            let t = format!(
                "kiln 1\nscene t\ntimeline fps=24 frames=1..10\nrender res={N}x{N} view=Standard shutter=0\nworld color=1,1,1 strength=0.3\n\
                 mesh skin plane size=5\ncam C pos=0,0,4 rot=0,0,0 lens=100\n{look}{rest}\n"
            );
            let opts = kiln_render::IrOptions {
                only: only.map(|f| (f, [N, N])),
                ..Default::default()
            };
            let id = s
                .load_ir_with(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."), &opts)
                .unwrap();
            s.set_frame(frame).unwrap();
            let f = s.render(&req).unwrap();
            let bytes = s.shot_info(id).unwrap().upload_bytes;
            s.unload(id).unwrap();
            (f.rgba, bytes)
        };
        for (only, frame) in [(vec![1], 1), (vec![1, 10], 10)] {
            let (all, few) = (draw("", None, frame), draw("", Some(only.clone()), frame));
            let (shift, worst) = apart(&all.0, &few.0);
            eprintln!("{mode} frames {only:?}: {} of {} bytes, {shift:+.3} brighter, 8 x 8 pixels at most {worst:.2} apart", few.1, all.1);
            assert!(
                few.1 * 10 < all.1 * 6,
                "{mode} {only:?}: {} of {}",
                few.1,
                all.1
            );
            assert!(
                shift.abs() < 0.2 && worst < 2.5,
                "{mode} {only:?}: {shift} {worst}"
            );
        }
        // the few long light hairs are never thinned: without them it would be another picture, further off than the 2.5 above
        let bald = apart(&draw("", None, 1).0, &draw("bald", Some(vec![1]), 1).0);
        eprintln!("{mode} without the light hairs: {bald:.2?}");
        assert!(bald.1 > 3.0, "{mode}: {bald:?}");
        assert_eq!(
            draw(mirror, None, 5).1,
            draw(mirror, Some(vec![5]), 5).1,
            "{mode}: a mirror can show any of them"
        );
        let lens = mirror.replace("base=1,1,1 ", "base=1,1,1,0.045 alpha=blend ");
        let (all, few) = (draw(&lens, None, 5), draw(&lens, Some(vec![5]), 5));
        let (shift, worst) = apart(&all.0, &few.0);
        eprintln!("{mode} behind a clear lens: {} of {} bytes, {shift:+.3} brighter, 8 x 8 pixels at most {worst:.2} apart", few.1, all.1);
        assert!(
            few.1 * 10 < all.1 * 6 && shift.abs() < 0.2 && worst < 2.5,
            "{mode}: the shine of a clear lens is too faint to keep them all"
        );
    }
}

/// What lets a ray pass changes nothing in the picture, however close behind it the next thing lies: short hair that lies flat
/// 0.04 mm under a clear sheet (alpha 0) or a film of clear glass, skin that touches the sheet, the shade of a card behind it.
/// On the Mac rays went on 0.1 mm behind the sheet, and everywhere 0.2 mm behind the glass, and missed the hair and the skin.
/// Glass may differ by 0.03: light that leaves the skin starts 0.2 mm above it, so a closer pane does not hold any of it back.
#[test]
fn a_clear_sheet_hides_nothing_close_behind_it() {
    let Some(mut s) = session() else { return };
    let flat = "world color=1,1,1\nobj Skin mesh=skin mat=skin\nstrands Skin count=6000 length=0.001 width=0.00005 lean=30,0,0 mat=fur\n";
    let shade = "world color=0,0,0\nobj Floor mesh=skin mat=skin\nlight L sun strength=3 rot=0,60,0\nobj Card mesh=skin mat=card pos=0.0173,0,0.01004\n";
    // in one plane, each with a turn of its own: seen at a slant, the distances differ by rounding or not at all
    let slant = "world color=1,1,1\nobj P rot=0,30,0\nobj Skin parent=P mesh=skin mat=skin\n";
    let sheet = |mat: &str, pos: &str| format!("obj Sheet mesh=skin mat={mat} pos={pos}\n");
    let mut bad = vec![];
    for (what, scene, without, with, most) in [
        (
            "hair under a clear sheet",
            flat,
            String::new(),
            sheet("clear", "0,0,0.00004"),
            0.01,
        ),
        (
            "a clear sheet on the skin",
            flat,
            String::new(),
            sheet("clear", "0,0,0"),
            0.01,
        ),
        (
            "a clear sheet on a tilted skin",
            slant,
            String::new(),
            "obj Sheet parent=P mesh=skin mat=clear rot=180,0,20\n".to_string(),
            0.002,
        ),
        (
            "hair under glass, farther and close",
            flat,
            sheet("glass", "0,0,0.0005"),
            sheet("glass", "0,0,0.00004"),
            0.03,
        ),
        (
            "the shade of a card",
            shade,
            String::new(),
            sheet("clear", "0.0173,0,0.01"),
            0.01,
        ),
    ] {
        for (mode, req) in modes(N) {
            let mut look = |sheet: &str| {
                let t = format!(
                    "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nmesh skin plane size=0.02\nmat skin base=0.8,0.5,0.4 rough=1 specular=0\n\
                     mat fur base=0.02,0.02,0.02 rough=0.5\nmat clear base=1,1,1,0 alpha=blend\nmat glass base=1,1,1 transmission=1 rough=0 ior=1.01\n\
                     mat card base=0.5,0.5,0.5,0.995 alpha=blend\n{scene}{sheet}cam C pos=0,0,0.5 rot=0,0,0 lens=1000\n"
                );
                s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
                    .unwrap();
                mean(&s.render(&req).unwrap(), N, 16)
            };
            let (a, b) = (look(&without), look(&with));
            eprintln!("{mode}, {what}: {a:.4?}, {b:.4?}");
            if (0..3).any(|c| (a[c] - b[c]).abs() > most) {
                bad.push(format!("{mode}, {what}: {a:.4?} became {b:.4?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

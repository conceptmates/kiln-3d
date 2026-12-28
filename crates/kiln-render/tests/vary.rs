//! `mat vary=` (uneven gloss, copies that differ a little). Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`);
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

fn render(s: &mut Session, req: &RenderRequest, mat: &str, things: &str) -> Frame {
    let t = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=1,1,1 strength=0.2\nmat m {mat}\nmesh ball sphere r=0.5 mat=m\n\
         mesh small sphere r=0.35 mat=m\n{things}\nlight Sun sun strength=2 angle=20 rot=20,10,0\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
    s.render(req).unwrap()
}

fn modes() -> [(&'static str, RenderRequest); 2] {
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 64) };
    [("pt", pt), ("fast", RenderRequest::fast_final(N, N, 8))]
}

/// Mean difference of two pictures in levels.
fn apart(a: &Frame, b: &Frame) -> f64 {
    let sum: f64 = a.rgba.iter().zip(&b.rgba).map(|(a, b)| f64::from(a.abs_diff(*b))).sum();
    sum / a.rgba.len() as f64
}

/// Mean level of the middle of the columns around `x`.
fn level(f: &Frame, x: u32) -> f64 {
    let at = |x: u32, y: u32| f64::from(f.rgba[((y * N + x) * 4) as usize]);
    let px = (x - 4..x + 4).flat_map(|x| (N / 2 - 4..N / 2 + 4).map(move |y| (x, y)));
    px.map(|(x, y)| at(x, y)).sum::<f64>() / 64.0
}

#[test]
fn the_pattern_sticks_to_the_object() {
    let Some(mut s) = session() else { return };
    let metal = "base=0.8,0.8,0.8 metal=1 rough=0.35";
    let vary = format!("{metal} vary=1");
    let at = |x: f32, y: f32| format!("obj A mesh=ball pos={x},{y},0\ncam C pos={x},{y},3 rot=0,0,0 lens=80");
    for (mode, req) in modes() {
        let even = render(&mut s, &req, metal, &at(0.0, 0.0));
        let here = render(&mut s, &req, &vary, &at(0.0, 0.0));
        let there = render(&mut s, &req, &vary, &at(2.75, 1.375));
        let (pattern, slid) = (apart(&even, &here), apart(&here, &there));
        eprintln!("{mode}: the pattern changes {pattern:.3} levels, moving the ball and the camera {slid:.3}");
        assert!(pattern > 0.5, "{mode}: no pattern, {pattern:.3} levels");
        assert!(slid < 0.15 * pattern, "{mode}: the pattern slides, {slid:.3} of {pattern:.3} levels");
    }
}

/// Three equal balls get three brightnesses, a pair stays a pair. Neighbours are much alike (the number comes from the place), but
/// not where one grove ends and the next begins, 16 m from the middle for balls of this size.
#[test]
fn only_three_or_more_equal_copies_differ() {
    let Some(mut s) = session() else { return };
    let row = |third: &str| {
        format!(
            "obj Left mesh=ball pos=14.9,0,0\nobj Mid mesh=ball pos=16,0,0\nobj Right mesh={third} pos=17.1,0,0\n\
             cam C pos=16,0,8 rot=0,0,0 ortho=3.3"
        )
    };
    for (mode, req) in modes() {
        let mut see = |mat: &str, third: &str| {
            let f = render(&mut s, &req, &format!("base=0.5,0.5,0.5 rough=0.9 {mat}"), &row(third));
            [16, 48, 80].map(|x| level(&f, x))
        };
        let (three, pair, off) = (see("vary=1", "ball"), see("vary=1", "small"), see("vary=0", "ball"));
        eprintln!("{mode}: three {three:.1?}, pair {pair:.1?}, vary=0 {off:.1?}");
        let gap = |a: f64, b: f64| (a - b).abs();
        assert!(gap(three[0], three[1]).max(gap(three[1], three[2])) > 2.0, "{mode}: the copies are the same: {three:.1?}");
        assert!(gap(pair[0], pair[1]) < 1.5 && gap(off[0], off[1]) < 1.5 && gap(off[1], off[2]) < 1.5, "{mode}: {pair:.1?} {off:.1?}");
    }
}

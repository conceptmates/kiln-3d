//! The same picture asked for twice is the same picture. On Apple cards `fast` once left blocks of 8 x 4 pixels wrong,
//! others in every render, up to 400 in a small still with fog, fire or a shadow catcher (kiln patch k144).
//! Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use std::sync::atomic::{AtomicBool, Ordering};

use kiln_render::{Assets, RenderRequest, Session};

const W: u32 = 480;
const H: u32 = 270;
const HEAD: &str = "kiln 1\nscene t\ntimeline fps=24 frames=1..8\nrender res=480x270 view=Standard\n\
     mat Wall base=0.55,0.52,0.48 rough=0.9\nmat Red base=0.7,0.05,0.03 rough=0.35\nmat White base=0.85,0.85,0.85 rough=0.6\n\
     mat Label base=0.05,0.2,0.8,0.98 rough=0.4 alpha=blend\nmat Glow base=0,0,0 specular=0 emit=1,1,1 emit_strength=0.8\n\
     mesh wall plane size=40\nmesh card plane size=0.6\nmesh ball sphere r=0.4 seg=48 rings=24\nmesh box cube size=1\n\
     cam Eye pos=0,-5,1.4 rot=85,0,0 lens=35\n";
const THINGS: &str = "obj B mesh=ball mat=Red pos=-0.6,0,0.4\nobj C mesh=box mat=White pos=0.9,0,0.5\n\
     obj Lab mesh=card mat=Label pos=0.9,-0.6,1 rot=90,0,0\n";
const DAY: &str = "world color=0.5,0.55,0.6 strength=0.6\nlight Sun sun strength=3 angle=1 rot=40,0,30\n";

/// Blocks of 8 x 4 pixels in which the two pictures differ.
fn blocks(a: &[u8], b: &[u8]) -> usize {
    let mut hit = vec![false; (W.div_ceil(8) * H.div_ceil(4)) as usize];
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        let (px, py) = (i as u32 / 4 % W, i as u32 / 4 / W);
        hit[(py / 4 * W.div_ceil(8) + px / 8) as usize] |= x != y;
    }
    hit.iter().filter(|h| **h).count()
}

fn session() -> Result<Session, String> {
    Session::new().map_err(|e| e.to_string())
}

fn scene(rest: &str) -> kiln_ir::Scene {
    kiln_lang::parse(&format!("{HEAD}{rest}")).unwrap()
}

/// Alone on the card, and beside a second session that renders all the time.
#[test]
fn a_picture_is_the_same_every_time() {
    let mut s = match session() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(e),
    };
    let floor = "obj Floor mesh=wall mat=Wall";
    let plain = format!("{DAY}{floor}\n{THINGS}");
    let scenes = [
        ("a floor that only catches shadows", format!("{DAY}{floor} shadow_catcher=true\n{THINGS}")),
        ("a body of fog before a glowing floor", "world color=0,0,0\nobj Floor mesh=wall mat=Glow\nmat v volume=2 volume_color=0,0,0\n\
              mesh m cylinder r=0.3 depth=0.2 verts=64\nobj m mesh=m mat=v pos=0,0,3\n".to_string()),
        ("a body of fog in the sun", format!("{plain}mat v volume=1\nobj m mesh=ball mat=v pos=0.2,-1,0.9\n")),
        ("a fire", format!("{plain}smoke Fire pos=0,-0.8,0 fire=1 radius=0.25 detail=24 size=1,1,1.5 warm=0.5\n")),
        ("haze", plain.replacen("strength=0.6", "strength=0.6 fog=0.05", 1)),
        ("no fog, no catcher", plain.clone()),
    ];
    let req = RenderRequest::fast_final(W, H, 4);
    let mut bad = Vec::new();
    for beside in [false, true] {
        let stop = AtomicBool::new(false);
        std::thread::scope(|t| {
            if beside {
                t.spawn(|| {
                    let mut o = session().unwrap();
                    o.load(&scene(&plain), &mut Assets::new(".")).unwrap();
                    while !stop.load(Ordering::Relaxed) {
                        o.render(&req).unwrap();
                    }
                });
            }
            for (name, text) in &scenes {
                s.load(&scene(text), &mut Assets::new(".")).unwrap();
                s.set_frame(5).unwrap();
                let mut one = || {
                    s.reset_history(); // each picture on its own
                    s.render(&req).unwrap().rgba
                };
                let first = one();
                let off: Vec<usize> = (0..4).map(|_| blocks(&first, &one())).collect();
                eprintln!("{name}, second session {beside}: blocks that differ from the first picture {off:?}");
                if off.iter().any(|n| *n > 0) {
                    bad.push(format!("{name}, second session {beside}: {off:?} blocks"));
                }
            }
            stop.store(true, Ordering::Relaxed);
        });
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

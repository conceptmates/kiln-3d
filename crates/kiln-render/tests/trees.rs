//! Ray trees that are built while a film runs, on Vulkan (jolteon patch k187). Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`);
//! run it alone on the card.
#![cfg(target_os = "linux")]

use kiln_render::{Assets, Denoise, RenderRequest, Session};

mod balls;

const N: u32 = 192;

/// Two balls with fur come into the picture and two others go: the trees of the new ones are built then, one after the other when they may
/// share only a little memory, and again for the next picture when the card had no room for them. The picture stays the same.
#[test]
fn trees_come_in_turns_and_after_a_full_card() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("tree_balls.glb"), balls::glb(400)).unwrap();
    // the others stand high up by their bones: a skin without a file takes the start as its rest pose, so the place of its root moves nothing
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..12\nrender res={N}x{N} view=Standard\nworld color=0.5,0.6,0.7\n\
         mat m base=0.6,0.5,0.4 rough=0.6\nmesh floor plane size=12 mat=m\nobj Floor mesh=floor pos=0,0,-0.5\n\
         mesh balls from \"tree_balls.glb#Balls\"\nobj High\nobj C1 parent=High\nobj D1 parent=High\nskin High root=High joints=C1,D1\n\
         obj Others mesh=balls mat=m skin=High parent=High\nobj Rig\nobj A parent=Rig\nobj B parent=Rig\nskin Rig root=Rig joints=A,B\n\
         obj Balls mesh=balls mat=m skin=Rig parent=Rig\nlight Sun sun strength=2 rot=40,0,30\n\
         cam C pos=0,-6,1.5 rot=80,0,0 lens=50\nclip m\ntrack m A.pos linear 0:-0.8,0,0 12:-1,0,0\ntrack m B.pos linear 0:0.8,0,0 12:1,0,0\n\
         track m C1.pos linear 0:-0.8,0,1.6 12:-1,0,1.6\ntrack m D1.pos linear 0:0.8,0,1.6 12:1,0,1.6\ntrack m Others.vis step 0:1 5:0\n\
         track m Balls.vis step 0:0 5:1\nmat fur base=0.5,0.3,0.2 rough=0.5\nstrands Balls count=60000 length=0.08 width=0.001 mat=fur\n"
    );
    let scene = kiln_lang::parse(&t).unwrap();
    let req = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 64) };
    let mut look = |scene: &kiln_ir::Scene, knob: Option<(&str, &str)>| {
        // read when a scene is loaded; this is the only test in this program
        for k in ["KILN_TREE_TURN_MB", "KILN_TREE_FAIL"] {
            match knob {
                Some((name, v)) if name == k => std::env::set_var(k, v),
                _ => std::env::remove_var(k),
            }
        }
        s.load(scene, &mut Assets::new(dir)).unwrap();
        let mut at = |f: Option<i64>| f.map_or(Ok(0.0), |f| s.set_frame(f)).and_then(|_| s.render(&req)).map(|f| f.rgba);
        let empty = at(Some(2)).unwrap();
        let first = at(Some(8));
        let refused = first.as_ref().err().map(|e| e.to_string());
        // the next picture where it stands, the same step once more, and one after it
        let pictures = [first.or_else(|_| at(None)).unwrap(), at(Some(8)).unwrap(), at(Some(10)).unwrap()];
        (empty, pictures, refused, s.memory().allocated_bytes >> 20)
    };
    let mean = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / a.len() as f64;
    let own = look(&scene, None);
    assert!(own.2.is_none() && mean(&own.0, &own.1[0]) > 5.0, "the balls do not come: {:?}", own.2);
    let mut refusals = 0;
    // the first request is for the new tree of the others at frame 2
    for (name, v) in [("KILN_TREE_TURN_MB", "0"), ("KILN_TREE_FAIL", "2"), ("KILN_TREE_FAIL", "3"), ("KILN_TREE_FAIL", "4")] {
        let got = look(&scene, Some((name, v)));
        let off = [0, 1, 2].map(|i| mean(&own.1[i], &got.1[i]));
        eprintln!("{name}={v}: {off:.3?} of 255 off, {} MiB (alone {} MiB), refused: {:?}", got.3, own.3, got.2);
        // another tree gives a ray other hairs of those that touch
        assert!(off.iter().all(|o| *o < 3.0), "{name}={v}: {off:?}");
        assert!(got.2.as_ref().is_none_or(|e| name == "KILN_TREE_FAIL" && e.contains("out of memory")), "{:?}", got.2);
        refusals += u32::from(got.2.is_some());
    }
    assert!(refusals >= 2, "only {refusals} refusals: nothing was tested");
    // without fur nothing else asks for the trees before a picture; 2: the memory of the balls at frame 8
    let bare = kiln_lang::parse(&t.replace("strands Balls count=60000 length=0.08 width=0.001 mat=fur\n", "")).unwrap();
    let (own, got) = (look(&bare, None), look(&bare, Some(("KILN_TREE_FAIL", "2"))));
    assert!(own.2.is_none() && got.2.is_some(), "without fur: {:?}, {:?}", own.2, got.2);
    let off = mean(&own.1[0], &got.1[0]);
    assert!(off < 1.0, "without fur: {off} of 255 off");
}

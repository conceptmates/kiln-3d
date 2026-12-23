//! `render round=`: sharp outer edges that catch the light like real ones, in both of Kiln's modes. Needs a GPU (skips without one unless
//! `KILN_REQUIRE_GPU=1`); run it alone on the graphics card.

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session};

const N: u32 = 64;

/// A box stands with an edge towards the camera and the sun shines from the camera. Both faces turn 45 degrees away from it; on the
/// edge the normal looks at it, so the edge is 1.41 times as bright, and between them it follows the bend.
#[test]
fn an_edge_catches_the_light() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let to = |v: u8| if v < 11 { f64::from(v) / 255.0 / 12.92 } else { ((f64::from(v) / 255.0 + 0.055) / 1.055).powf(2.4) };
    let (r, metre) = (0.2, 1.6 / f64::from(N)); // radius of the bend, metres to a pixel
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) }), ("fast", RenderRequest::fast_final(N, N, 32))] {
        for (what, scale) in [("a box of 1 m", "size=1\nobj b mesh=b mat=m rot=0,0,45"), ("the same, scaled", "size=2\nobj b mesh=b mat=m rot=0,0,45 scale=0.5")] {
            let mut look = |round: &str| -> Vec<f64> {
                let t = format!(
                    "kiln 1\nscene t\nrender res={N}x{N} view=Standard {round}\nworld color=0,0,0 reflect=0\nmat m base=0.5,0.5,0.5 rough=1 specular=0\n\
                     mesh b cube {scale}\nlight s sun rot=90,0,0 strength=3 angle=0.1\ncam C pos=0,-5,0 rot=90,0,0 ortho=1.6\n"
                );
                s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
                let f: Frame = s.render(&req).unwrap();
                (0..N).map(|x| (28..36).map(|y| to(f.rgba[((y * N + x) * 4) as usize])).sum::<f64>() / 8.0).collect()
            };
            let (sharp, auto, bent) = (look(""), look("round=auto"), look("round=0.2"));
            let face = sharp[20];
            let mut worst = 0.0f64;
            for x in 8..56u32 {
                // on the face, from the edge in the middle and from the one at the outline
                let d = (f64::from(x) - 31.5).abs() * metre * 2f64.sqrt();
                let bend = |d: f64| {
                    let w = 0.5 * (1.0 - d / r).max(0.0);
                    w / (1.0 - w)
                };
                // all normals are 45 or 135 degrees off the view; the face behind the outline turns this one away from it
                let k = bend(d) - bend(1.0 - d);
                let want = face * (1.0 + k) / (1.0 + k * k).sqrt();
                worst = worst.max((bent[x as usize] / want - 1.0).abs());
            }
            eprintln!("{mode}, {what}: face {face:.4}, on the edge {:.4} (1.41 times is {:.4}), off by {worst:.4} at most", bent[31], face * 2f64.sqrt());
            assert!(face > 0.1 && worst < 0.03, "{mode}, {what}: {worst}");
            assert!((sharp[31] / face - 1.0).abs() < 0.02, "{mode}, {what}: without `round` the edge is as bright as the face");
            // by size: 7 mm, a third of a pixel, and nothing beside it
            assert!((auto[20] / face - 1.0).abs() < 0.01 && auto[31] >= sharp[31] - 0.004, "{mode}, {what}: {:.4} {:.4}", auto[20], auto[31]);
        }
    }
}

/// The far edge of a table seen flat (10 degrees) under an even sky: its normal would lean away from the viewer and mirror
/// the inside of the table, a dark line. The far half of the top stays as bright as without `round`; the near edge, turned to the
/// viewer, mirrors less of the sky and may be darker.
#[test]
fn the_far_edge_of_a_table_has_no_dark_line() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) }), ("fast", RenderRequest::fast_final(N, N, 32))] {
        let mut rows = |round: &str| -> Vec<f64> {
            let t = format!(
                "kiln 1\nscene t\nrender res={N}x{N} view=Standard {round}\nworld color=0.4,0.4,0.4\nmat m base=0.5,0.5,0.5 rough=0.3\n\
                 mesh b cube size=1\nobj b mesh=b mat=m pos=0,0,-0.5\ncam C pos=0,-4.924,0.868 rot=80,0,0 ortho=0.4\n"
            );
            s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
            let f: Frame = s.render(&req).unwrap();
            (0..N).map(|y| (16..48).map(|x| f64::from(f.rgba[((y * N + x) * 4) as usize])).sum::<f64>() / 32.0).collect()
        };
        // the top is 27.8 rows high, in the middle of the picture, its far edge first
        let (plain, bent) = (rows(""), rows("round=0.2"));
        let part: Vec<f64> = (20..44).map(|y| bent[y] / plain[y]).collect();
        let (least, most) = part[..12].iter().fold((f64::MAX, 0.0f64), |(a, b), x| (a.min(*x), b.max(*x)));
        eprintln!("{mode}: far rows of the top with round / without {least:.3} to {most:.3}, near edge {:.3}", part[23]);
        assert!(least > 0.95 && most < 1.05, "{mode}: {least} {most}");
    }
}

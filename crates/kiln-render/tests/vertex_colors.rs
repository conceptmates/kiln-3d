//! Vertex colours (`mat vcol=true`, patch c01) next to particles (k90): both keep data in the same vertex words.
//! Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it on an otherwise idle GPU.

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

fn frames(s: &mut Session, rest: &str) -> Vec<Frame> {
    let t = format!(
        "kiln 1\nscene t\ntimeline fps=24 frames=0..10\nrender res={N}x{N} view=Standard\n\
         world color=1,1,1 strength=0.6\nlight L sun strength=2 rot=30,0,0\ncam C pos=0,0,4 rot=0,0,0\n{rest}\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new("."))
        .unwrap();
    s.set_time(5.0).unwrap();
    let pt = RenderRequest {
        denoise: Denoise::Off,
        ..RenderRequest::pt(N, N, 64)
    };
    [pt, RenderRequest::fast_final(N, N, 16)]
        .iter()
        .map(|r| s.render(r).unwrap())
        .collect()
}

/// Largest difference of a channel, and how many pixels are not the backdrop's colour in `a`.
fn compare(a: &Frame, b: &Frame) -> (u8, usize) {
    let worst = a
        .rgba
        .iter()
        .zip(&b.rgba)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap();
    let drawn = a
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[..3] != a.rgba[..3])
        .count();
    (worst, drawn)
}

#[test]
fn a_particle_quad_has_its_own_colour_not_vertex_colours() {
    let Some(mut s) = session() else { return };
    let dots = "particles D from=box area=2,2,0.1 burst=0:40 life=9 gravity=0 draw=dot size=0.2 color=#5cf opacity=0.7 mat=M";
    let plain = frames(&mut s, &format!("mat M rough=1\n{dots}"));
    let vcol = frames(&mut s, &format!("mat M rough=1 vcol=true\n{dots}"));
    for (a, b) in plain.iter().zip(&vcol) {
        let (worst, drawn) = compare(a, b);
        assert!(drawn > 200, "the dots are in view ({drawn} pixels)");
        assert_eq!(worst, 0);
    }
}

/// Count, mean and range (largest minus smallest) of the pixels that are not the backdrop.
fn drawn(f: &Frame) -> (f64, [f64; 3], [u8; 3]) {
    let px: Vec<&[u8; 4]> = f
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[..3] != f.rgba[..3])
        .collect();
    let n = px.len() as f64;
    let mean = [0, 1, 2].map(|k| px.iter().map(|p| f64::from(p[k])).sum::<f64>() / n);
    let range = [0, 1, 2].map(|k| {
        let v = px.iter().map(|p| p[k]);
        v.clone().max().unwrap_or(0) - v.min().unwrap_or(0)
    });
    (n, mean, range)
}

#[test]
fn a_mesh_copy_keeps_the_vertex_colours_of_its_mesh() {
    let Some(mut s) = session() else { return };
    let scene = |hide: bool, rest: &str| {
        format!(
            "mat M rough=1 vcol=true\ncode K {{\n  m = grid(2, 4, 4); c = []\n  for v in m.verts {{ c.push([v.x/2 + 0.5, v.y/2 + 0.5, 0.1]) }}\n  \
             obj(Chip, mesh={{verts=m.verts, faces=m.faces, colors=c}}, mat=M, hide={hide})\n  {rest}\n}}"
        )
    };
    let chip = frames(&mut s, &scene(false, ""));
    let line =
        "kiln(\"particles P from=point burst=0:1 life=9 gravity=0 draw=inst inst=Chip align=up\")";
    let copy = frames(&mut s, &scene(true, line));
    for (a, b) in chip.iter().zip(&copy) {
        // a copy stands upright with a turn of its own: compare what a turn does not change
        let ((na, ma, ra), (nb, mb, rb)) = (drawn(a), drawn(b));
        assert!(
            na > 2000.0 && (nb / na - 1.0).abs() < 0.04,
            "same size in view: {na} and {nb} pixels"
        );
        for k in 0..3 {
            assert!(
                (ma[k] - mb[k]).abs() < 4.0,
                "mean colour {ma:.1?} and {mb:.1?}"
            );
            assert!(ra[k].abs_diff(rb[k]) < 16, "range {ra:?} and {rb:?}");
        }
        assert!(ra[0] > 120 && ra[1] > 120, "the gradient is there: {ra:?}");
    }
}

/// Mean of the 8 x 8 pixels in the middle: the smallest leaf covers 16 of them each way.
fn middle(f: &Frame) -> [f64; 3] {
    let at = |x: u32, y: u32, k: usize| f64::from(f.rgba[((y * N + x) * 4) as usize + k]);
    let r = N / 2 - 4..N / 2 + 4;
    [0, 1, 2].map(|k| r.clone().flat_map(|y| r.clone().map(move |x| (x, y))).map(|(x, y)| at(x, y, k)).sum::<f64>() / 64.0)
}

/// `vary=` keeps a number in the same word as the flag for flat strands: at some sizes the colours were gone (k224).
#[test]
fn vary_keeps_the_vertex_colours_at_every_size() {
    let Some(mut s) = session() else { return };
    // the numbers of these sizes differ in every bit that counts
    for size in ["0.5", "0.7", "1", "1.4", "2"] {
        let mut look = |vary: &str| {
            let t = format!(
                "mat M base=1,1,1 rough=1 specular=0 vcol=true{vary}\ncode K {{\n  m = grid({size}, 4, 4); c = []\n  \
                 for v in m.verts {{ c.push([0.05, 0.5, 0.1]) }}\n  obj(Leaf, mesh={{verts=m.verts, faces=m.faces, colors=c}}, mat=M)\n}}"
            );
            frames(&mut s, &t)
        };
        let (plain, uneven) = (look(""), look(" vary=0.25"));
        for (mode, (a, b)) in ["pt", "fast"].iter().zip(plain.iter().zip(&uneven)) {
            let (a, b) = (middle(a), middle(b));
            eprintln!("{size} m, {mode}: {a:.1?}, with vary {b:.1?}");
            assert!(a[1] > 2.0 * a[0], "{size} m, {mode}: a green leaf in view, {a:.1?}");
            assert!((0..3).all(|k| (a[k] - b[k]).abs() < 4.0), "{size} m, {mode}: {a:.1?} became {b:.1?}");
        }
    }
}

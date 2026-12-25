//! A large path-traced picture in parts ([`Session::set_parts`]): the rays, the motion blur and the compositor give the picture that is
//! drawn whole, byte for byte, and one that OIDN cleaned in pieces looks the same. Needs a GPU, OIDN also `KILN_OIDN`.
use kiln_render::{Assets, Denoise, RenderRequest, Session};

const SCENE: &str = "kiln 1
scene main
timeline fps=30 frames=0..1
render shutter=0.5
world color=0.2,0.25,0.35
mat floor base=0.8,0.8,0.8 rough=0.9
mat red base=0.8,0.05,0.05 rough=0.3
mat glow base=0,0,0 emit=1,0.7,0.3 emit_strength=12
mesh box cube size=1 mat=red
mesh slab cube size=1 mat=floor
mesh lamp cube size=1 mat=glow
obj Floor mesh=slab pos=0,0,-0.05 scale=4,4,0.1
obj Box mesh=box pos=0,0,0.25 scale=0.5,0.5,0.5
obj Lamp mesh=lamp pos=0.7,0.2,0.3 scale=0.12,0.12,0.5
cam Cam lens=35 pos=0,-4,1.2 rot=80,0,0
light Key area power=300 pos=-1,-1,2
clip go
track go Box.pos linear 0:-0.4,0,0.25 1:0.4,0,0.25
comp up exposure ev=0.5
comp low vector_math in=up op=minimum b=0.7,0.7,0.7
comp out mix in=render b=low fac=0.6
";

#[test]
fn a_picture_in_parts_is_the_whole_picture() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    s.load(&kiln_lang::parse(SCENE).expect("scene"), &mut Assets::new(".")).expect("load");
    for denoise in [Denoise::Off, Denoise::Kiln, Denoise::Oidn] {
        if let (Denoise::Oidn, Err(why)) = (denoise, s.oidn()) {
            kiln_skip::skip(format!("no Open Image Denoise ({why}; set KILN_OIDN)"));
            continue;
        }
        // neither side is a multiple of a workgroup, and the bands of rows are not all the same
        let req = RenderRequest { denoise, ..RenderRequest::pt(405, 227, 4) };
        s.set_parts(1);
        let whole = s.render(&req).expect("whole").rgba;
        assert!(s.last_comp_ms().is_some(), "the graph did not run");
        // the second time in 2 x 2 it finds the memory of the first
        for n in [2, 3, 2, 2] {
            s.set_parts(n);
            assert_eq!(s.parts(), n as usize);
            let got = s.render(&req).expect("in parts").rgba;
            let off = || whole.iter().zip(&got).map(|(a, b)| a.abs_diff(*b));
            let (mean, over) = (off().map(f64::from).sum::<f64>() / got.len() as f64, off().filter(|d| *d > 6).count());
            eprintln!("{denoise:?} {n} x {n}: {mean:.4} of 255 off, {over} values by more than 6");
            match denoise {
                Denoise::Oidn => assert!(mean < 0.15 && over < got.len() / 2000, "{n} x {n}: {mean} {over}"),
                _ => assert!(mean == 0.0, "{denoise:?} {n} x {n}: {mean} {over}"),
            }
        }
        s.set_parts(1);
        assert!(s.render(&req).expect("whole").rgba == whole, "{denoise:?}: not the same picture afterwards");
    }

    // Kiln's own denoiser needs buffers that a picture without one leaves small; nothing in between gives those back
    let [off, own] = [Denoise::Off, Denoise::Kiln].map(|denoise| RenderRequest { denoise, ..RenderRequest::pt(405, 227, 4) });
    let whole = s.render(&own).expect("whole").rgba;
    s.set_parts(2);
    for _ in 0..2 {
        s.render(&off).expect("in parts");
        assert!(s.render(&own).expect("in parts").rgba == whole, "after a picture without a denoiser");
    }

    // on a Mac the buffers of OIDN's network are kept for the next picture of the same size, and for no other
    #[cfg(target_os = "macos")]
    if s.oidn().is_ok() {
        let mut held = |w, h| {
            s.render(&RenderRequest::pt(w, h, 1)).expect("in parts");
            s.denoiser_keeps() >> 20
        };
        let first = held(1280, 720);
        let (larger, other) = (held(1920, 1080), held(1600, 900));
        let again = held(1280, 720);
        eprintln!("kept after 1280x720: {first} MB, 1920x1080: {larger} MB, 1600x900: {other} MB, 1280x720 again: {again} MB");
        // a buffer that the last run still held makes it one more
        assert!(first > 0 && again <= first * 3 / 2, "{first} MB became {again} MB");
    }
}

//! Card memory that runs out ends a frame of an edit with an error, and the next frame is drawn as before. (A Mac has one memory
//! for all: it swaps and refuses nothing.) A program of its own: nothing else draws while the card is full.
#![cfg(target_os = "linux")]
use kiln_seq::gpu::{Gpu, TexKind};

#[test]
fn a_full_card_is_an_error_and_the_next_frame_is_right() {
    if std::env::var("KILN_REQUIRE_GPU").as_deref() != Ok("1") {
        return kiln_skip::skip("set KILN_REQUIRE_GPU=1 to run GPU tests");
    }
    let bg = [0.2, 0.4, 0.6, 1.0];
    let mut g = Gpu::new(1920, 1080).expect("KILN_REQUIRE_GPU=1 but no GPU adapter");
    let want = g.compose_now(bg, &[]).unwrap();

    // pictures of 64 MB until there is no room for another: the next frame says so
    let mut held = Vec::new();
    let full = loop {
        held.push(g.texture(TexKind::Rgba, 4096, 4096));
        if let Err(e) = g.compose_now(bg, &[]) {
            break e;
        }
    };
    assert!(full.code == "E_GPU" && full.msg.contains("out of memory"), "{full}");
    let other = Gpu::new(7680, 4320).err().expect("no room for another one");
    assert!(other.msg.contains("out of memory"), "{other}");

    drop(held);
    assert!(g.compose_now(bg, &[]).unwrap() == want, "another frame after the card was full");
    assert!(Gpu::new(1920, 1080).unwrap().compose_now(bg, &[]).unwrap() == want, "another compositor after the card was full");
}

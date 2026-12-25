//! Card memory that runs out is an error with the megabytes in it, and the next picture is drawn as before. (A Mac has one
//! memory for all: it swaps and refuses nothing.) A program of its own: nothing else draws while the card is full.
#![cfg(target_os = "linux")]
use kiln_comp::{Comp, Graph};
use std::time::Instant;

#[test]
fn a_full_card_is_an_error_and_the_next_picture_is_right() {
    if std::env::var("KILN_REQUIRE_GPU").as_deref() != Ok("1") {
        return kiln_skip::skip("set KILN_REQUIRE_GPU=1 to run GPU tests");
    }
    let mut c = Comp::new().expect("KILN_REQUIRE_GPU=1 but no GPU adapter");
    let (w, h) = (2048, 1024); // 32 MB
    let px: Vec<f32> = (0..w * h).flat_map(|i| [(i % w) as f32 / 900.0, (i / w) as f32 / 500.0, 0.5, 1.0]).collect();
    let glow = Graph::parse("comp g glare type=bloom quality=high threshold=1 size=0.6").unwrap();
    let want = c.run(&glow, &px, w, h).unwrap();
    c.trim();

    // copies of one picture until there is no room for another
    let one = c.upload(&px, w, h).unwrap();
    let mut held = Vec::new();
    let t = Instant::now();
    let full = loop {
        match c.run_image(&Graph::default(), &one) {
            Ok(i) => held.push(i),
            Err(e) => break e,
        }
    };
    assert!(full.code == "E_GPU" && full.msg.contains("out of memory: 32 MB wanted"), "{full}");
    for _ in 0..2 {
        let e = c.run(&glow, &px, w, h).unwrap_err();
        assert!(e.msg.contains("out of memory"), "{e}");
    }
    assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
    drop(held);
    assert!(c.run(&glow, &px, w, h).unwrap() == want, "another picture after the card was full");
}

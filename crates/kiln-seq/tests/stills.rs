//! `stills` (previews, checks) and `Options::grab` (frames read back from an encode) give the
//! same composited pixels. GPU + GPU encoder: `#[ignore]`, run with `--include-ignored` through
//! the GPU lock.
use kiln_mcp::gpu::EditScenes;
use std::path::Path;

#[test]
#[ignore = "GPU + NVENC/VideoToolbox: cargo test -- --include-ignored"]
fn stills_match_the_grabbed_frames() {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("kiln-seq-stills");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let src = "kiln 1\nseq res=320x180 fps=30\nstrip bg color=#204060 frames=1..20\nstrip t text=\"KILN\" size=48 color=#ffcc00 frames=5..15 ch=2\n";
    let doc = kiln_lang::seq::parse_doc(src).unwrap();
    let st = kiln_seq::stills(&doc, &d, &[3, 10], &Default::default(), &mut EditScenes::default()).expect("stills");
    assert_eq!(st.len(), 2);
    assert_eq!(
        (st[0].w, st[0].h, st[0].rgb.len()),
        (320, 180, 320 * 180 * 3)
    );
    // frame 3: the background only; frame 10: yellow glyphs in the middle
    let px = |s: &kiln_seq::Still, x: u32, y: u32| {
        let i = ((y * s.w + x) * 3) as usize;
        [s.rgb[i], s.rgb[i + 1], s.rgb[i + 2]]
    };
    let bg = px(&st[0], 10, 10);
    assert!(
        (bg[0] as i32 - 0x20).abs() < 6 && (bg[2] as i32 - 0x60).abs() < 6,
        "{bg:?}"
    );
    let yellow = |s: &kiln_seq::Still| {
        s.rgb
            .chunks(3)
            .filter(|p| p[0] > 200 && p[1] > 150 && p[2] < 90)
            .count()
    };
    assert_eq!(yellow(&st[0]), 0);
    assert!(yellow(&st[1]) > 100);
    let o = kiln_seq::Options {
        grab: vec![3, 10],
        ..Default::default()
    };
    let r = kiln_seq::render(&doc, &d, &d.join("g.mp4"), &o, &mut EditScenes::default()).expect("render");
    assert_eq!(
        r.stills.iter().map(|s| s.frame).collect::<Vec<_>>(),
        vec![3, 10]
    );
    assert_eq!(r.stills[0].rgb, st[0].rgb);
    assert_eq!(r.stills[1].rgb, st[1].rgb);
}

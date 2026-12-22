//! Kiln patch k64: PIZ-compressed OpenEXR world maps (OpenEXR's lossless wavelet + Huffman codec, common in HDRI
//! libraries) decode exactly as OpenEXR does. Each fixture pair was written by Blender 5.3.1 (OpenEXR 3) from one
//! float buffer, once as PIZ and once as ZIP; the ZIP decoder is the reference. Covers HALF RGB at odd sizes, FLOAT
//! RGBA (two 16-bit words per sample) and a few-valued HALF image.
use jolteon_cpu::env::{load_env_image, load_openexr_env};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// The `compression` attribute's code.
fn compression(b: &[u8]) -> u8 {
    let key = b"compression\0compression\0";
    let i = b.windows(key.len()).position(|w| w == key).expect("compression attribute");
    b[i + key.len() + 4]
}

#[test]
fn piz_exr_decodes_like_openexr() {
    for (stem, w, h) in [("half_rgb", 21, 19), ("float_rgba", 24, 13), ("narrow_half", 40, 40)] {
        let (piz, zip) = (fixture(&format!("piz_{stem}.exr")), fixture(&format!("piz_{stem}_zip.exr")));
        assert_eq!((compression(&piz), compression(&zip)), (4, 3), "{stem}: fixture codecs");
        let a = load_openexr_env(stem, &piz).unwrap_or_else(|e| panic!("{stem}: {e}"));
        let b = load_openexr_env(stem, &zip).unwrap();
        assert_eq!((a.width, a.height), (w, h), "{stem}");
        let bits = |t: &[f32]| t.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&a.rgba32f), bits(&b.rgba32f), "{stem}: PIZ pixels differ from ZIP");
        assert!(a.rgba32f.iter().any(|v| *v > 0.1), "{stem}: decoded all dark");
        // the generic entry point (magic-byte detection) takes the same path
        assert_eq!(bits(&load_env_image(stem, &piz).unwrap().rgba32f), bits(&a.rgba32f));
    }
}

#[test]
fn truncated_piz_is_an_error_not_a_panic() {
    let piz = fixture("piz_half_rgb.exr");
    for cut in [piz.len() - 1, piz.len() - 200, piz.len() / 2] {
        assert!(load_openexr_env("cut", &piz[..cut]).is_err(), "cut at {cut}");
    }
}

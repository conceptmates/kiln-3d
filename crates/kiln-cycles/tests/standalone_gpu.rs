//! Standalone Cycles (the `KILN_CYCLES` binary, OptiX) renders what the XML says. GPU, so ignored by
//! default (`cargo test -p kiln-cycles --test standalone_gpu -- --ignored`, under the GPU lock); also
//! skips when `KILN_CYCLES` (and Blender's `config.ocio`, or `KILN_OCIO`) are not set up.
use kiln_cycles::color::read_exr;
use kiln_cycles::standalone::{render, CyclesCfg};
use std::path::{Path, PathBuf};

fn cfg(work: &Path) -> Option<CyclesCfg> {
    let binary = PathBuf::from(std::env::var_os("KILN_CYCLES")?);
    let ocio = std::env::var_os("KILN_OCIO")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("sdk/blender-5.3.1-linux-x64/5.3/datafiles/colormanagement/config.ocio")
        });
    (binary.is_file() && ocio.is_file()).then(|| CyclesCfg {
        binary,
        ocio,
        work: work.join("cycles"),
    })
}

/// A cube corner seen close up, sun-lit: `bevel=` must round the edges (the Bevel node used to be
/// dropped by Cycles' XML reader, "Unknown output socket", so bevel and no bevel matched to .9999).
#[test]
#[ignore = "GPU (OptiX): run with --ignored under the GPU lock"]
fn standalone_cycles_renders_the_bevel_node() {
    let tmp = std::env::temp_dir().join(format!("kiln-cycles-bevel-gpu-{}", std::process::id()));
    let Some(cfg) = cfg(&tmp) else {
        kiln_skip::skip("KILN_CYCLES / config.ocio not set up");
        return;
    };
    let scene = |bevel: &str| {
        kiln_lang::parse(&format!(
            "kiln 1\nscene bevel{}\nrender res=160x90\nworld color=0.2,0.22,0.25 strength=1\n\
             mat red base=0.7,0.12,0.08 rough=0.35{bevel}\nmesh box cube size=0.6\n\
             obj Box mesh=box pos=0,0,0.3 rot=0,0,25 mat=red\nlight Sun sun strength=3 rot=40,0,30\n\
             cam C pos=0,-1.6,1.1 rot=62,0,0\n",
            bevel.len()
        ))
        .unwrap()
    };
    let mut img = vec![];
    for b in ["", " bevel=0.05"] {
        let s = scene(b);
        let fr = render(&s, Path::new("."), &[0], 16, &tmp.join(&s.name), &cfg).unwrap();
        assert!(fr[0].errors.is_empty(), "Cycles errors: {:?}", fr[0].errors);
        img.push(read_exr(&fr[0].exr).unwrap());
    }
    let (a, b) = (&img[0], &img[1]);
    assert_eq!(a.px.len(), b.px.len());
    // pixels that changed by more than 0.05 (linear): the rounded edges
    let changed =
        a.px.iter()
            .zip(&b.px)
            .filter(|(p, q)| (0..3).map(|c| (p[c] - q[c]).abs()).fold(0.0, f32::max) > 0.05)
            .count();
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        changed >= 40,
        "bevel changed only {changed} px of {}",
        a.px.len()
    );
}

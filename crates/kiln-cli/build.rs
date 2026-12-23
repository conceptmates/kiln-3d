//! `KILN_SOURCE`: a fingerprint of the sources this `kiln` was built from. `kiln render --hosts` compares it, so one
//! film is never rendered by two different renderers.
use std::path::{Path, PathBuf};

fn walk(d: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let (p, n) = (e.path(), e.file_name());
        if p.is_dir() {
            if n != "target" && n != "tests" && n != "parity" && n != "examples" {
                walk(&p, out);
            }
        } else if p.extension().is_some_and(|x| ["rs", "wgsl", "slang", "glsl", "metal", "toml", "kc", "txt"].iter().any(|k| x == *k)) {
            out.push(p);
        }
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![];
    for d in ["crates", "vendor"] {
        println!("cargo::rerun-if-changed={}", root.join(d).display());
        walk(&root.join(d), &mut files);
    }
    files.sort();
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for f in files {
        for b in std::fs::read(&f).unwrap_or_default() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    println!("cargo::rustc-env=KILN_SOURCE={h:016x}");
}

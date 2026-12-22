//! The recreated three.js examples (`examples/three`) pass `kiln check`, with smaller counts where a debug build is slow.
use std::path::Path;
use std::process::Command;

#[test]
fn three_examples_run() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/three");
    let tmp = std::env::temp_dir().join(format!("kiln_three_{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let mut n = 0;
    let runs: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "kiln"))
        .map(|p| {
            let mut t = std::fs::read_to_string(&p).unwrap();
            assert!(t.lines().count() <= 80, "{} is too long", p.display());
            for (a, b) in [
                ("cells=1000", "cells=40"),
                ("cells=700", "cells=40"),
                ("w=1024", "w=128"),
                ("count=160000", "count=2000"),
                ("n=128", "n=24"),
                ("n=100 ", "n=20 "),
                ("frames=0..180", "frames=0..20"),
                ("frames=0..125", "frames=0..20"),
            ] {
                t = t.replace(a, b);
            }
            let f = tmp.join(p.file_name().unwrap());
            std::fs::write(&f, t).unwrap();
            n += 1;
            let c = Command::new(env!("CARGO_BIN_EXE_kiln"))
                .arg("check")
                .arg(&f)
                .output();
            (f, c.unwrap())
        })
        .collect();
    std::fs::remove_dir_all(&tmp).unwrap();
    for (f, o) in runs {
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(
            o.status.success() && out.starts_with("ok"),
            "{}: {out}",
            f.display()
        );
    }
    assert_eq!(n, 12);
}

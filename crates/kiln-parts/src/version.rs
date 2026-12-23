//! Kept files carry [`GEN_VERSION`] in their names. This test notices what changed without a new one.
use crate::{bark, sprig, GEN_VERSION};
use std::fmt::Write;

/// What the generators make, in numbers: points, faces and a sum over places and colours; for pictures the sum of their bytes.
fn made() -> String {
    let mut o = format!("{GEN_VERSION}\n");
    let kinds = ["oak", "birch", "fir"];
    let mut all: Vec<(String, Vec<String>)> = crate::catalog()
        .iter()
        .map(|d| (d.name.to_string(), vec![]))
        .collect();
    for k in kinds {
        for d in ["near", "mid", "far"] {
            for part in ["tree", "trunk", "litter"] {
                all.push((
                    part.into(),
                    vec![format!("kind={k}"), format!("detail={d}")],
                ));
            }
        }
    }
    for (part, args) in all {
        let kv: Vec<_> = args
            .iter()
            .filter_map(|a| a.split_once('='))
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        let m = crate::make(&part, &kv).expect("part").mesh;
        let place: f64 = m
            .verts
            .iter()
            .map(|v| v.x.abs() + 2.0 * v.y.abs() + 3.0 * v.z.abs() + 0.1 * v.x)
            .sum();
        let colour: f64 = m
            .faces
            .iter()
            .flat_map(|f| f.colors.iter().flatten())
            .map(|c| f64::from(*c))
            .sum();
        let (v, f) = (m.verts.len(), m.faces.len());
        writeln!(
            o,
            "{part} {} {v} {f} {place:.6} {colour:.4}",
            args.join(",")
        )
        .expect("text");
    }
    for k in [bark::Kind::Oak, bark::Kind::Birch, bark::Kind::Fir] {
        for (what, files) in [("bark", bark_px(k)), ("leaves", sprig_px(k))] {
            for px in files {
                let sum: u64 = px.iter().map(|b| u64::from(*b)).sum();
                writeln!(o, "{what} {k:?} {} 0 {sum} 0", px.len()).expect("text");
            }
        }
    }
    o
}

fn bark_px(k: bark::Kind) -> Vec<Vec<u8>> {
    k.pictures().into_iter().map(|p| p.1).collect()
}

fn sprig_px(k: bark::Kind) -> Vec<Vec<u8>> {
    sprig::pictures(k).into()
}

/// Same but for the last digits, which differ between machines.
fn same(a: &str, b: &str) -> bool {
    let near = |(a, b): (&str, &str)| {
        a == b
            || matches!((a.parse::<f64>(), b.parse::<f64>()), (Ok(x), Ok(y)) if (x - y).abs() <= 1e-5 * x.abs().max(1.0))
    };
    a.split(' ').count() == b.split(' ').count() && a.split(' ').zip(b.split(' ')).all(near)
}

#[test]
fn a_change_needs_a_new_version() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/made.txt");
    let old = std::fs::read_to_string(file).unwrap_or_default();
    let new = made();
    let raised = old.lines().next() != new.lines().next();
    if raised && std::env::var_os("KILN_BLESS").is_some() {
        return std::fs::write(file, new).expect("made.txt");
    }
    assert!(
        !raised,
        "GEN_VERSION is new: write the numbers with KILN_BLESS=1 cargo test -p kiln-parts a_change_needs"
    );
    let bad: Vec<_> = old
        .lines()
        .zip(new.lines())
        .filter(|(a, b)| !same(a, b))
        .map(|(a, b)| format!("{a}\n  now {b}"))
        .collect();
    assert!(
        bad.is_empty() && old.lines().count() == new.lines().count(),
        "changed, but kept files would still be used: raise GEN_VERSION in lib.rs\n{}",
        bad.join("\n")
    );
}

/// The version is in every name.
#[test]
fn kept_files_have_the_version_in_their_names() {
    let def = crate::find("tree").expect("tree");
    let p = crate::params::defaults(def.params);
    let key = format!("{GEN_VERSION}\n{}", crate::part_key(def, &p));
    assert!(crate::part_rel_path(def, &p).contains(&crate::params::fnv1a_hex(&key)));
    let dir = std::env::temp_dir().join(format!("kp-version-{}", std::process::id()));
    let hash = |name: &str| crate::params::fnv1a_hex(&format!("{GEN_VERSION} {name}"));
    let [a, b] = bark::Kind::Fir.ensure(&dir).expect("bark");
    assert!(a.contains(&hash("fir")) && b.contains(&hash("fir")));
    let [a, b] = sprig::ensure(bark::Kind::Fir, &dir).expect("leaves");
    assert!(a.contains(&hash("fir_needles")) && b.contains(&hash("fir_needles")));
    std::fs::remove_dir_all(&dir).ok();
}

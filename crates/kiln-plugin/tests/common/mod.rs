#![allow(dead_code)]
use kiln_plugin::*;
use std::path::{Path, PathBuf};

/// A small prim-only scene. Floor top at z=0; Table top at z=0.8 (x -1..1, y -0.5..0.5);
/// Box (1 m cube) rests on the table (z 0.8..1.8); Ball floats (z 1.75..2.25).
pub const SCENE: &str = "kiln 1
scene t
mat red base=1,0,0
mesh box cube size=1 mat=red
mesh slab cube size=1
obj Floor mesh=slab pos=0,0,-0.05 scale=10,10,0.1
obj Table mesh=slab pos=0,0,0.75 scale=2,1,0.1
obj Box mesh=box pos=0,0,1.3
obj Ball mesh=box pos=3,0,2 scale=0.5,0.5,0.5
cam Cam pos=0,-8,2 rot=80,0,0
";

pub fn scene() -> kiln_ir::Scene {
    kiln_lang::parse(SCENE).unwrap()
}

/// Fresh scratch dir under target/tmp.
pub fn dir(tag: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("kp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/examples")
}

/// Write a plugin folder `<root>/<name>` with a manifest and one entry file.
pub fn plugin(
    root: &Path,
    name: &str,
    kind: &str,
    entry: &str,
    body: &str,
    caps: &[&str],
    extra: &str,
) {
    let d = root.join(name);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join(entry), body).unwrap();
    let caps: Vec<String> = caps.iter().map(|c| format!("\"{c}\"")).collect();
    std::fs::write(
        d.join(MANIFEST),
        format!(
            "name = \"{name}\"\nversion = \"0.1.0\"\nkind = \"{kind}\"\nentry = \"{entry}\"\ncapabilities = [{}]\n{extra}\n[[op]]\nname = \"go\"\ndesc = \"test op\"\n",
            caps.join(", ")
        ),
    )
    .unwrap();
}

pub fn host(root: &Path) -> Host {
    let reg = Registry::discover(&[(root.to_path_buf(), Origin::Project)]);
    assert!(reg.broken.is_empty(), "{:?}", reg.broken);
    Host::new(reg, HostConfig::default())
}

fn wat_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// WAT plugin that runs `body` then returns `out` (a static string at offset 1024).
pub fn wat(out: &str, body: &str, imports: &str) -> String {
    format!(
        r#"(module
  {imports}
  (memory (export "memory") 4)
  (data (i32.const 1024) "{}")
  (global $calls (mut i32) (i32.const 0))
  (func (export "kiln_abi") (result i32) i32.const 1)
  (func (export "kiln_reserve") (param i32) (result i32) i32.const 65536)
  (func (export "kiln_call") (param i32) (result i64)
    {body}
    (i64.or (i64.shl (i64.const 1024) (i64.const 32)) (i64.const {})))
)"#,
        wat_str(out),
        out.len()
    )
}

pub fn codes(e: &[PluginError]) -> Vec<&'static str> {
    e.iter().map(|e| e.code).collect()
}

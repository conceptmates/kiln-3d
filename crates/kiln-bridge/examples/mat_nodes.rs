//! Print the `mat_graph(...)` calls the bridge sends to Blender for a `.kiln` file (tools/mat_parity.py runs them).
fn main() {
    let f = std::path::PathBuf::from(std::env::args().nth(1).expect("scene.kiln"));
    let s = kiln_lang::parse(&std::fs::read_to_string(&f).expect("read")).unwrap_or_else(|e| panic!("{e:?}"));
    let base = f.parent().expect("dir");
    let opts = kiln_bridge::compile::Opts { native_materials: true, cache: base.join("cache") };
    let plan = kiln_bridge::compile::plan(&s, base, &opts).expect("plan");
    let c = kiln_bridge::compile::compile(&s, &plan).expect("compile");
    c.script.lines().filter(|l| l.starts_with("mat_graph(")).for_each(|l| println!("{l}"));
}

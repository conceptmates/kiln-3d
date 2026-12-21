//! Geometry Nodes (`geo` lines) for the backends and oracles: every graph evaluated by kiln-geo
//! and written back as plain IR (inline meshes; instances as child objects sharing the
//! instanced mesh id, so kiln-render builds one BLAS per mesh, not one copy per instance).
use kiln_ir::{MeshSrc, Scene};
use std::borrow::Cow;
use std::path::Path;

/// `s` with its geo graphs evaluated, plus per-graph stats (empty when `s` has none).
pub fn lowered<'a>(s: &'a Scene, dir: &Path) -> (Cow<'a, Scene>, Vec<kiln_geo::Stat>) {
    if !kiln_geo::has_geo(s) {
        return (Cow::Borrowed(s), vec![]);
    }
    let mut assets = kiln_io::glb::Assets::new(dir);
    let mut load = |m: &kiln_ir::Mesh| match &m.src {
        MeshSrc::Ref(r) => kiln_io::load::mesh_data(&mut assets, r).ok(),
        MeshSrc::Prim(p) => Some(kiln_io::prim::build(p)),
        MeshSrc::Inline(d) => Some((**d).clone()),
    };
    let (out, st) = kiln_geo::lower(s, &mut load);
    (Cow::Owned(out), st)
}

/// One line per graph: what it made, or why it failed.
///
/// ```
/// let st = kiln_geo::Stat { obj: "Trees".into(), instances: 412, ms: 2.5, ..Default::default() };
/// assert_eq!(kiln_mcp::geolower::stat_lines(&[st]), "\ngeo Trees: 412 instances (2.5 ms)");
/// ```
pub fn stat_lines(st: &[kiln_geo::Stat]) -> String {
    let mut t = String::new();
    for s in st {
        if let Some(e) = &s.err {
            t += &format!("\n! geo {}: {e}", s.obj);
            continue;
        }
        let mut parts = vec![];
        if s.instances > 0 {
            parts.push(format!("{} instances", s.instances));
        }
        if s.faces > 0 {
            parts.push(format!("{} verts {} faces", s.verts, s.faces));
        }
        if s.points > 0 {
            parts.push(format!(
                "{} points (not rendered; instance or realize them)",
                s.points
            ));
        }
        if s.curves > 0 {
            parts.push(format!(
                "{} curves (not rendered; curve_to_mesh them)",
                s.curves
            ));
        }
        if parts.is_empty() {
            parts.push("empty".into());
        }
        t += &format!("\ngeo {}: {} ({:.1} ms)", s.obj, parts.join(", "), s.ms);
    }
    t
}

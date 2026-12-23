//! Geometry Nodes (`geo` lines) for the backends and oracles: every graph evaluated by kiln-geo
//! and written back as plain IR (inline meshes; instances as child objects sharing the
//! instanced mesh id, so kiln-render builds one BLAS per mesh, not one copy per instance).
use kiln_ir::Scene;
use std::borrow::Cow;
use std::path::Path;

/// `s` with its geo graphs evaluated, plus per-graph stats (empty when `s` has none).
///
/// `code` blocks run first; when one has a mistake the scene stays without what they make (edits are refused before
/// that, see [`code`]).
pub fn lowered<'a>(s: &'a Scene, dir: &Path) -> (Cow<'a, Scene>, Vec<kiln_geo::Stat>) {
    lowered_at(s, dir, None)
}

/// [`lowered`], but `code` blocks bake only `frames` (first and last), where the scene allows it.
pub fn lowered_at<'a>(
    s: &'a Scene,
    dir: &Path,
    frames: Option<(i32, i32)>,
) -> (Cow<'a, Scene>, Vec<kiln_geo::Stat>) {
    if !kiln_geo::has_geo(s) && s.code.is_empty() && !s.things_move() {
        return (Cow::Borrowed(s), vec![]);
    }
    let mut assets = kiln_io::glb::Assets::new(dir);
    assets.frames = frames;
    let s = kiln_io::code::lowered(s, &mut assets).map_or(Cow::Borrowed(s), |r| r.0);
    if !kiln_geo::has_geo(&s) {
        return (s, vec![]);
    }
    let (out, st) = kiln_io::geo::lowered(&s, &mut assets);
    (Cow::Owned(out), st)
}

/// `low`, which is `s` lowered, with the relief of its materials' height pictures near the camera: for what draws.
pub fn raised<'a>(s: &Scene, low: Cow<'a, Scene>, dir: &Path) -> Cow<'a, Scene> {
    if !low.materials.iter().any(|m| m.tex(kiln_ir::TexSlot::Height).is_some()) {
        return low;
    }
    let mut low = low.into_owned();
    kiln_io::geo::raised(s, &mut low, &mut kiln_io::glb::Assets::new(dir));
    Cow::Owned(low)
}

/// The frames to bake for a look at `frames`: with room for the shutter of motion blur.
///
/// ```
/// let mut s = kiln_ir::Scene::new("s");
/// assert_eq!(kiln_mcp::geolower::span(&s, &[7, 3]), Some((3, 7)));
/// s.render.shutter = 0.5;
/// assert_eq!(kiln_mcp::geolower::span(&s, &[7]), Some((5, 9)));
/// ```
pub fn span(s: &Scene, frames: &[i32]) -> Option<(i32, i32)> {
    let more = match s.shutter() {
        x if x > 0.0 => x.ceil() as i32 + 1,
        _ => 0,
    };
    Some((frames.iter().min()? - more, frames.iter().max()? + more))
}

/// Run the `code` blocks: what each did, or the first mistake.
pub fn code(s: &Scene, dir: &Path) -> Result<Vec<kiln_code::Stat>, Vec<kiln_lang::Error>> {
    kiln_io::code::lowered(s, &mut kiln_io::glb::Assets::new(dir)).map(|r| r.1)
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
            let (kind, e) = e.split_once("paint: ").map_or(("geo", e.as_str()), |x| ("paint on", x.1));
            t += &format!("\n! {kind} {}: {e}", s.obj);
            continue;
        }
        if s.levels > 0 {
            t += &format!(
                "\nsubsurf {}: level {}, {} verts {} quads ({:.1} ms)",
                s.obj, s.levels, s.verts, s.faces, s.ms
            );
            continue;
        }
        if s.disp {
            t += &format!("\ndisp {}: {} triangles ({:.0} ms)", s.obj, s.faces, s.ms);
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
        if !s.note.is_empty() {
            t += &format!("\n! geo {}: {}", s.obj, s.note);
        }
    }
    t
}

//! Geometry Nodes (`geo` lines) for the backends and oracles: every graph evaluated by kiln-geo
//! and written back as plain IR (inline meshes; instances as child objects sharing the
//! instanced mesh id, so kiln-render builds one BLAS per mesh, not one copy per instance).
use kiln_io::fit::{Fit, LIBRARY, MOST};
use kiln_io::glb::Assets;
use kiln_ir::Scene;
use std::borrow::Cow;
use std::path::Path;

/// Said when plants of `hosts` get their colours by chance: that looks like confetti, real ones turn in groves.
pub fn grove_lines(s: &Scene, hosts: &[String]) -> String {
    let plant = |name: &str| {
        let o = s.objects.iter().find(|o| o.name == name)?;
        let kiln_ir::ObjKind::Mesh(m) = &o.kind else { return None };
        let part = s.mesh(m.mesh)?.extras.get("part")?.as_str()?;
        Some(matches!(part.split('?').next()?, "tree" | "bush" | "fern" | "tuft"))
    };
    let mut out = String::new();
    for o in s.objects.iter().filter(|o| hosts.contains(&o.name)) {
        for n in o.geo.iter().flat_map(|g| &g.nodes).filter(|n| n.kind == "place") {
            let tinted = matches!(n.arg("tint"), Some(kiln_ir::GeoArg::Num(v)) if v.first().is_some_and(|x| *x > 0.0));
            if tinted && n.arg("tint_by").is_none() && kiln_geo::place::names(n).iter().any(|x| plant(x) == Some(true)) {
                out += &format!("\ngeo {}: tint= colours the plants by chance; tint_by=place gives groves, as in a real wood", o.name);
            }
        }
    }
    out
}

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
        // what lies on a sea is where the water takes it
        return (kiln_io::water::afloat(s), vec![]);
    }
    let mut assets = kiln_io::glb::Assets::new(dir);
    assets.frames = frames;
    let s = kiln_io::code::lowered(s, &mut assets).map_or(Cow::Borrowed(s), |r| r.0);
    let s = kiln_io::water::aboard(s);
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

/// `low`, which is `s` lowered, with pictures as large as the cameras need them ([`kiln_io::fit`]): for the native renderers.
/// The size is for the whole take, also where only the frames `part` of it are baked.
pub fn fitted<'a>(s: &Scene, low: Cow<'a, Scene>, part: Option<(i32, i32)>, files: &mut Assets) -> (Cow<'a, Scene>, Vec<Fit>) {
    if low.materials.iter().all(|m| m.tex.is_empty()) {
        return (low, vec![]);
    }
    let mut low = low.into_owned();
    if part.is_none() {
        let fits = kiln_io::fit::fit(&mut low, files);
        return (Cow::Owned(low), fits);
    }
    // `verts` code is what costs, and it moves no camera and no object
    let mut all = s.clone();
    all.code.retain(|c| c.kind != kiln_ir::code::CodeKind::Verts);
    let mut all = lowered(&all, &files.base.clone()).0.into_owned();
    let fits = kiln_io::fit::fit(&mut all, files);
    for m in &all.materials {
        let to = low.materials.iter_mut().find(|x| x.name == m.name);
        if let (Some(x), Some(to)) = (m.extras.get(MOST), to) {
            to.extras.insert(MOST.into(), x.clone());
        }
    }
    (Cow::Owned(low), fits)
}

/// Which pictures of the library are too small for how near the camera comes, and the name of a larger one: one line, or "".
///
/// ```
/// let f = |want, file: u32, src: &str| kiln_io::fit::Fit { mat: "Wall".into(), src: src.into(), file, want, most: file };
/// let brick = "assets/polyhaven/red_brick_2k/red_brick_diff_2k.jpg";
/// assert_eq!(
///     kiln_mcp::geolower::small(&[f(3300.0, 2048, brick)]),
///     "\npictures too small for so near a camera: Wall is seen at 3300 pixels, its file has 2048 (red_brick@4k)"
/// );
/// // nearly enough, the largest there is, a file of one's own
/// let own = "assets/wall.jpg";
/// assert_eq!(kiln_mcp::geolower::small(&[f(2400.0, 2048, brick), f(9000.0, 4096, brick), f(3300.0, 1024, own)]), "");
/// ```
pub fn small(fits: &[Fit]) -> String {
    let mut all: Vec<&Fit> = fits.iter().filter(|f| f.file < 4096 && f.want > 1.5 * f.file as f32).collect();
    all.sort_by(|a, b| (b.want / b.file as f32).total_cmp(&(a.want / a.file as f32)));
    let one = |f: &&Fit| {
        let at = f.src.split(LIBRARY).nth(1)?.split('/').next()?;
        let (id, _) = at.rsplit_once('_')?;
        let next = if f.want > 2048.0 { "4k" } else { "2k" };
        Some(format!("{} is seen at {:.0} pixels, its file has {} ({id}@{next})", f.mat, f.want, f.file))
    };
    let all: Vec<String> = all.iter().filter_map(one).collect();
    if all.is_empty() {
        return String::new();
    }
    let more = if all.len() > 3 { format!("; {} more", all.len() - 3) } else { String::new() };
    format!("\npictures too small for so near a camera: {}{more}", all[..all.len().min(3)].join("; "))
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

/// Lines without the time something took, which is another one every time.
///
/// ```
/// let t = "geo Trees: 412 instances (2.5 ms)\ncode Fly: 181 frames (0.1 ms, kept)\n  a (b)";
/// assert_eq!(kiln_mcp::geolower::untimed(t), "geo Trees: 412 instances\ncode Fly: 181 frames\n  a (b)");
/// ```
pub fn untimed(t: &str) -> String {
    let cut = |l: &str| match l.rfind(" (").map(|i| (i, &l[i + 2..])) {
        Some((i, r)) if r.ends_with(" ms)") || r.ends_with(" ms, kept)") => l[..i].to_string(),
        _ => l.to_string(),
    };
    t.split('\n').map(cut).collect::<Vec<_>>().join("\n")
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_part_of_a_take_has_the_pictures_of_the_whole() {
        let dir = std::env::temp_dir().join(format!("kiln-fitted-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::GrayImage::new(4096, 4096).save(dir.join("a.png")).unwrap();
        // code brings the camera to the wall at frame 60
        let s = kiln_lang::parse(
            "render res=1000x500\nmat M base_tex=\"a.png\"\nmesh p plane size=2 mat=M\nobj a mesh=p rot=90,0,0\nobj b mesh=p rot=90,0,0 pos=0,9,0\n\
             cam C lens=36 sensor=36 rot=90,0,0 pos=0,-10,0\ntimeline fps=24 frames=1..120\n\
             code come frame {\n  C.pos.y = -10 + 8.7*(1 - abs(frame - 60)/60)\n}\ncode wave verts on=b {\n  pos.z += 0.01*sin(time)\n}\n",
        )
        .unwrap_or_else(|e| panic!("{e:?}"));
        let of = |part| {
            let low = super::lowered_at(&s, &dir, part).0;
            let (low, fits) = super::fitted(&s, low, part, &mut super::Assets::new(&dir));
            (low.materials[0].extras.get("kiln_most").cloned(), fits[0].most)
        };
        assert_eq!(of(None), (Some(2048.into()), 2048));
        assert_eq!(of(Some((1, 2))), of(None));
        std::fs::remove_dir_all(&dir).ok();
    }
}

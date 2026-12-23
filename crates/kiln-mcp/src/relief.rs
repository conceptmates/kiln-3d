//! Height pictures of scanned surfaces: how deep they are (Poly Haven does not say), and what the reply tells about the
//! relief they give ([`kiln_geo::relief`]).
use crate::assets::{Fetched, Lib};
use crate::text::{kv, quote, tokens, unquote};
use kiln_io::carve;
use kiln_ir::{Id, Scene, TexSlot};
use kiln_oracle::report::num;
use std::path::Path;

/// From this mean roughness on a surface is full of hollows that swallow its shine: soil, leaves, bark, brick, plaster. With
/// the shine of smooth plastic, the default, a low sun lays a pale sheen over them and their colour is gone.
pub const DULL: f32 = 0.65;
/// What the line of such a surface gets.
pub const SHINE: &str = "specular=0.25";

/// The depth of the height map in `f`, fitted to its normal map, and whether it is dull. The height map leaves when the two
/// do not fit: the normal map alone then does.
pub(crate) fn measure(f: &mut Fetched, dir: &Path) {
    let read = |slot: &str| {
        let m = f.maps.iter().find(|m| m.0 == slot)?;
        std::fs::read(dir.join(&m.1)).ok()
    };
    let deep = read("height").and_then(|h| kiln_io::relief::fit(&h, &read("normal")?));
    f.dull = read("mr").and_then(|m| kiln_io::photo::open(&m).ok()).is_some_and(|m| {
        let sum: u64 = m.px.iter().map(|p| u64::from(p[1])).sum();
        sum as f32 >= DULL * 255.0 * m.px.len() as f32
    });
    f.relief = deep.unwrap_or(0.0);
    if deep.is_none() {
        f.misfit = f.maps.iter().any(|m| m.0 == "height");
        f.maps.retain(|m| m.0 != "height");
    }
}

/// How the surfaces an edit touched get their relief: a line for each object, at most four.
pub fn lines(s: &Scene, dir: &Path, touched: &[Id]) -> String {
    let deep = |m: &Id| s.material(*m).is_some_and(|m| m.relief > 0.0 && m.tex(TexSlot::Height).is_some());
    let of = |o: &&kiln_ir::Object| s.obj_mats(o).iter().any(|m| deep(m) && (touched.contains(m) || touched.contains(&o.id)));
    let names: Vec<&str> = s.objects.iter().filter(of).map(|o| o.name.as_str()).collect();
    if names.is_empty() {
        return String::new();
    }
    let low = crate::geolower::lowered(s, dir).0;
    let mut plan = kiln_io::geo::relief_plan(s, &low, &mut kiln_io::glb::Assets::new(dir));
    plan.retain(|r| names.contains(&r.obj.as_str()));
    let n = |x: f32, d| num(x.into(), d);
    let mut t = String::new();
    for r in plan.iter().take(4) {
        t += &match r.why {
            None => format!("\nrelief {}: real, {} mm deep, {} pixels at {} m from the camera", r.obj, n(r.deep * 1000.0, 0), n(r.px, 0), n(r.dist, 1)),
            Some(why) if r.px > 0.0 => format!("\nrelief {}: normal picture only, {why} ({} mm at {} m)", r.obj, n(r.deep * 1000.0, 0), n(r.dist, 1)),
            Some(why) => format!("\nrelief {}: normal picture only, {why}", r.obj),
        };
    }
    if plan.len() > 4 {
        t += &format!("\nrelief: {} more", plan.len() - 4);
    }
    t
}

/// Scans whose relief a photo of the same material can borrow: brightness says nothing about the height of these.
const LENT: &[(&str, &str)] = &[
    ("gravel", "sandy_gravel_02"),
    ("asphalt", "asphalt_02"),
    ("concrete", "concrete_floor_02"),
    ("plaster", "white_plaster_02"),
    ("grass", "withered_grass"),
];
/// Edges that do not meet worse than this are cut anew (the step over the edge against the usual one inside).
const MEETS: f32 = 1.5;

/// The words of a name: `OldOak`, `old_oak`, `old-oak.jpg`.
fn words(name: &str) -> Vec<String> {
    let (mut o, mut up) = (vec![String::new()], true);
    for c in name.chars() {
        if !c.is_alphabetic() || (c.is_uppercase() && !up) {
            o.push(String::new());
        }
        up = c.is_uppercase();
        o.last_mut().expect("one").extend(c.to_lowercase().filter(|c| c.is_alphabetic()));
    }
    o.retain(|w| !w.is_empty());
    o
}

/// What a photo cannot hold, added to its line `st` (made from `asked` by [`crate::web::rewrite`]; `was` = what stays of the
/// line in the scene): the relief of its material. Where brightness follows the height (stones, leaves, wood) it is guessed
/// from the photo, as steep as scans of that material are; else normals and gloss are borrowed from a scan. A photo of things
/// without rows whose edges do not meet is cut so that they do; `across` = the metres it shows, less after a cut. Returns the line
/// and what to say.
pub(crate) fn photo(asked: &str, was: &str, st: String, across: Option<&mut f32>, lib: &Lib, dir: &Path) -> (String, String) {
    let get = |s: &str, k: &[&str]| tokens(s).iter().find_map(|t| kv(&t.text).filter(|x| k.contains(&x.0)).map(|x| unquote(x.1)));
    let set = |k: &[&str]| get(&st, k).or_else(|| get(was, k)).is_some();
    let (Some(from), Some(file)) = (get(asked, &["tex"]), get(&st, &["base_tex"])) else { return (st, String::new()) };
    let says = |w: &[&str]| [&st, was].iter().any(|l| w.iter().any(|w| l.contains(w)));
    if says(&[" unlit", " toon"]) {
        return (st, String::new());
    }
    let mut named = words(&tokens(&st).get(1).map(|t| unquote(&t.text)).unwrap_or_default());
    named.extend(words(from.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("")));
    let Some(kind) = carve::known(named.iter().map(String::as_str)) else { return (st, String::new()) };
    // what the photo before got is not the agent's own
    let own = get(&st, &["specular"]).or_else(|| get(was, &["specular"]).filter(|v| *v != SHINE["specular=".len()..])).is_some();
    let shine = if kind.rough >= DULL && !own && !set(&["rough", "roughness", "mr_tex"]) { format!(" {SHINE}") } else { String::new() };
    // flat, but not shiny
    let flat = |st: String| if set(&["rough", "roughness", "mr_tex"]) { st } else { format!("{st} rough={}{shine}", kind.rough) };
    if says(&["bump", "disp", "normal ="]) || set(&["normal_tex", "height_tex", "mr_tex", "relief"]) {
        return (flat(st.clone()), String::new());
    }
    let m = match made(kind, &file, across, lib, dir) {
        Ok(Some(m)) => m,
        Ok(None) => return (st, String::new()),
        Err(e) => return (flat(st.clone()), format!("; no relief: {e}")),
    };
    let mut o: Vec<String> = tokens(&st).iter().filter(|t| m.base.is_none() || !kv(&t.text).is_some_and(|x| x.0 == "base_tex")).map(|t| t.text.clone()).collect();
    o.extend(m.base.map(|b| format!("base_tex={}", quote(&b))));
    // a repeat that was asked for goes for all of them
    let xf = get(&st, &["base_tex_xf"]);
    for (slot, f) in &m.maps {
        o.push(format!("{slot}_tex={}", quote(f)));
        o.extend(xf.as_ref().map(|x| format!("{slot}_tex_xf={x}")));
    }
    o.extend(m.deep.map(|d| format!("relief={}", num(d.into(), 4))));
    if !set(&["rough", "roughness"]) {
        o.push(format!("rough={}", if m.maps.iter().any(|x| x.0 == "mr") { 1.0 } else { kind.rough }));
    }
    (o.join(" ") + &shine, m.said)
}

struct Made {
    base: Option<String>,
    maps: Vec<(&'static str, String)>,
    deep: Option<f32>,
    said: String,
}

/// The files for a photo of `kind`, beside it. None for a cut-out.
fn made(kind: &carve::Kind, file: &str, across: Option<&mut f32>, lib: &Lib, dir: &Path) -> Result<Option<Made>, String> {
    let word = kind.words[0];
    let stem = Path::new(file).file_stem().unwrap_or_default().to_string_lossy();
    // one photo can be two materials
    let write = |what: &str, b: Vec<u8>| -> Result<String, String> {
        let f = Path::new(file).with_file_name(format!("{stem}_{word}_{what}")).to_string_lossy().replace('\\', "/");
        std::fs::write(dir.join(&f), b).map_err(|e| format!("{f}: {e}"))?;
        Ok(f)
    };
    let mut p = kiln_io::photo::open(&std::fs::read(dir.join(file)).map_err(|e| format!("{file}: {e}"))?)?;
    if p.cut {
        return Ok(None);
    }
    let (mut base, mut said, mut high) = (None, String::new(), None);
    let seam = kiln_io::photo::measure(&p).seam;
    if kind.cuts && seam[0].max(seam[1]) > MEETS {
        let was = p.w as f32;
        let (q, h) = carve::repeat(&p, &carve::guess(&p));
        if let Some(a) = across {
            *a *= q.w as f32 / was;
        }
        base = Some(write("tile.jpg", kiln_io::photo::jpg(&q)?)?);
        said += "; edges cut so that it repeats";
        (p, high) = (q, Some(h));
    }
    if let Some((_, id)) = LENT.iter().find(|x| x.0 == word) {
        let (l, _, _) = crate::assets::rewrite(&format!("mat {word} tex=polyhaven:{id}"), lib, dir).map_err(|e| format!("a photo of {word} does not show it, and none could be borrowed ({})", e.msg))?;
        let of = |k: &str| tokens(&l).iter().find_map(|t| kv(&t.text).filter(|x| x.0 == k).map(|x| unquote(x.1)));
        let maps = [("normal", "normal_tex"), ("mr", "mr_tex")].iter().filter_map(|(s, k)| Some((*s, of(k)?))).collect();
        said += &format!("; relief and gloss borrowed from polyhaven:{id}, a photo of {word} does not show its own");
        return Ok(Some(Made { base, maps, deep: None, said }));
    }
    let h = high.unwrap_or_else(|| carve::guess(kiln_io::photo::smaller(&p, 2048).as_ref().unwrap_or(&p)));
    let deep = carve::depth(&h, kind.slope * kind.guess, 0.2);
    let maps = vec![("normal", write("normal.jpg", kiln_io::photo::jpg(&carve::normals(&h, deep))?)?), ("height", write("height.png", carve::png(&h, 1024)?)?)];
    said += &format!("; relief read from light and dark ({word}), look: stains are not deep. normal_scale=0.5 halves it, relief=0 beside tex= leaves it flat");
    Ok(Some(Made { base, maps, deep: Some(deep), said }))
}

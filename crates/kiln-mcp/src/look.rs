//! What each render mode keeps of a scene's look, and the numbers behind `inspect what=color`
//! and `what=anim frames=...`.
//!
//! [`drops`] lists the scene features a mode loses, from the IR alone, so `scene open` and every
//! `render` reply can say it in one `!` line. Kiln pt / fast (`kiln-render`, Jolteon) have no
//! toon ramp (kiln-io exports toon materials as their flat emissive colour), no Line Art, no view
//! look (only the view transform is mapped), no compositor beyond Glare (Bloom), and glass
//! (transmission) comes out about half as bright as in Blender. Blender
//! Cycles has no Shader to RGB, so toon materials need EEVEE. `mode=blender engine=eevee` keeps
//! everything (Blender itself renders it).
use kiln_ir::math::{mat4_decompose, quat_to_euler, Mat4};
use kiln_ir::{LightKind, ObjKind, Scene, TexSlot};
use kiln_oracle::Image;
use std::path::{Path, PathBuf};

/// Directories with Jolteon-readable copies of world HDRIs (`<stem>.exr` / `world_<stem>.exr`,
/// ZIP/RLE/none), from `KILN_ENV_DIRS` (`:`-separated). Passed to `kiln-render` and used by
/// [`drops`].
pub fn env_dirs() -> Vec<PathBuf> {
    std::env::var_os("KILN_ENV_DIRS")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default()
}

/// EXR compression names by header code.
const EXR_COMP: [&str; 10] = [
    "NONE", "RLE", "ZIPS", "ZIP", "PIZ", "PXR24", "B44", "B44A", "DWAA", "DWAB",
];

/// Why Kiln pt / fast cannot read world HDRI `path` (relative to `dir`), or `None` when it can:
/// a `.hdr`, a scanline EXR with NONE/RLE/ZIP(S)/PIZ/DWAA/DWAB compression, or a copy in `env`.
///
/// ```
/// let d = std::env::temp_dir();
/// assert_eq!(kiln_mcp::look::hdri_problem("nope.exr", &d, &[]).unwrap(), "missing");
/// ```
pub fn hdri_problem(path: &str, dir: &Path, env: &[PathBuf]) -> Option<String> {
    let p = dir.join(path);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if env.iter().any(|d| {
        d.join(format!("{stem}.exr")).is_file() || d.join(format!("world_{stem}.exr")).is_file()
    }) {
        return None;
    }
    let bytes = match std::fs::read(&p) {
        Ok(b) => b,
        Err(_) => return Some("missing".into()),
    };
    if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exr")) {
        return None;
    }
    let (tiled, comp) = exr_header(&bytes)?;
    if tiled {
        return Some("tiled EXR".into());
    }
    // NONE, RLE, ZIPS, ZIP, PIZ (k64), DWAA, DWAB (k45) decode natively; PXR24, B44(A), newer do not
    (!matches!(comp, 0..=4 | 8 | 9)).then(|| {
        format!(
            "{} EXR",
            EXR_COMP.get(comp as usize).copied().unwrap_or("unknown")
        )
    })
}

/// `(tiled, compression code)` from an OpenEXR header.
fn exr_header(b: &[u8]) -> Option<(bool, u8)> {
    if b.get(..4)? != [0x76, 0x2f, 0x31, 0x01] {
        return None;
    }
    let tiled = b[5] & 0x02 != 0;
    let mut i = 8;
    let cstr = |i: &mut usize| -> Option<&[u8]> {
        let s = *i;
        let n = b.get(s..)?.iter().position(|c| *c == 0)?;
        *i = s + n + 1;
        Some(&b[s..s + n])
    };
    loop {
        let name = cstr(&mut i)?;
        if name.is_empty() {
            return Some((tiled, 0));
        }
        let _ty = cstr(&mut i)?;
        let size = i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize;
        i += 4;
        if name == b"compression" {
            return Some((tiled, *b.get(i)?));
        }
        i += size;
    }
}

/// Compositor node types Kiln pt / fast reproduce (or that carry no look of their own).
const KEPT_NODES: [&str; 5] = [
    "CompositorNodeRLayers",
    "CompositorNodeComposite",
    "CompositorNodeViewer",
    "NodeReroute",
    "NodeGroupOutput",
];

/// Engine `render mode=blender` uses when none is given: Cycles, or EEVEE when Cycles would drop
/// part of the scene (toon ramps). Agent test v2 toon agents passed engine=eevee 44 times.
///
/// ```
/// use kiln_ir::Engine;
/// let s = kiln_lang::parse("kiln 1\nscene s\nmat m base=1,0,0\n").unwrap();
/// assert_eq!(kiln_mcp::look::default_engine(&s), Engine::Cycles);
/// let s = kiln_lang::parse("kiln 1\nscene s\nramp t constant 0:0,0,0 0.5:1,1,1\nmat m base=1,0,0 toon=t\n").unwrap();
/// assert_eq!(kiln_mcp::look::default_engine(&s), Engine::Eevee);
/// // what both drop is no reason to change
/// let s = kiln_lang::parse("kiln 1\nscene s\nsmoke F fire=1\nrender lut=a.cube\n").unwrap();
/// assert_eq!(kiln_mcp::look::default_engine(&s), Engine::Cycles);
/// ```
pub fn default_engine(s: &Scene) -> kiln_ir::Engine {
    let of = |m| drops(s, Path::new("."), m);
    let eevee = of("eevee");
    if of("cycles").iter().all(|d| eevee.contains(d)) {
        kiln_ir::Engine::Cycles
    } else {
        kiln_ir::Engine::Eevee
    }
}

/// Scene features `mode` drops: `fast` / `pt` (Kiln), `cycles` / `eevee` (Blender). `dir`
/// resolves relative asset paths (the world HDRI).
///
/// ```
/// let mut s = kiln_ir::Scene::new("s");
/// let d = std::path::Path::new(".");
/// s.render.look = "AgX - Punchy".into(); // AgX looks with the AgX view are native (k47)
/// assert!(kiln_mcp::look::drops(&s, d, "pt").is_empty());
/// s.render.view = "Filmic".into();
/// s.render.look = "Filmic - High Contrast".into();
/// assert_eq!(kiln_mcp::look::drops(&s, d, "fast"), vec!["look Filmic - High Contrast"]);
/// assert!(kiln_mcp::look::drops(&s, d, "eevee").is_empty());
/// ```
pub fn drops(s: &Scene, dir: &Path, mode: &str) -> Vec<String> {
    let mut d = vec![];
    let toon = s.materials.iter().filter(|m| m.toon.is_some()).count();
    if let (Some(l), "cycles" | "eevee") = (&s.render.lut, mode) {
        d.push(format!("lut={l} (fast and pt use it)"));
    }
    if matches!(mode, "cycles" | "eevee") {
        let gas = s.objects.iter().filter(|o| o.phys.as_ref().is_some_and(|p| p.smoke.is_some()));
        let gas: Vec<&str> = gas.map(|o| o.name.as_str()).collect();
        if !gas.is_empty() {
            d.push(format!("smoke of {} (fast and pt draw it)", gas.join(", ")));
        }
        let wet = s.objects.iter().filter(|o| o.phys.as_ref().is_some_and(|p| p.liquid.is_some()));
        let wet: Vec<&str> = wet.map(|o| o.name.as_str()).collect();
        if !wet.is_empty() {
            d.push(format!("liquid of {} (fast and pt draw it)", wet.join(", ")));
        }
    }
    match mode {
        "fast" | "pt" => {
            if let Some(h) = &s.world.hdri {
                if let Some(why) = hdri_problem(h, dir, &env_dirs()) {
                    let name = Path::new(h)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(h);
                    d.push(format!("world HDRI {name} ({why}, so no world light)"));
                }
            }
            // fast draws toon ramps, Shader to RGB and Line Art (k42, k43) and refracts glass (k49);
            // pt draws toon ramp bands and rim too (k65, k66), not Line Art, and its glass is a bit darker
            let glass = s.materials.iter().filter(|m| m.transmission > 0.5).count();
            if glass > 0 && mode == "pt" {
                d.push(format!("glass on {} a bit darker than Cycles", mats(glass)));
            }
            if !s.lineart.is_empty() && mode == "pt" {
                d.push(format!("Line Art ({}; fast draws it)", s.lineart.len()));
            }
            // AgX and its looks are native (k47); other views' looks are not
            let look = s.render.look.trim();
            let agx = s.render.view.starts_with("AgX") && look.starts_with("AgX - ");
            if !(look.is_empty() || look == "None" || agx) {
                d.push(format!("look {look}"));
            }
            let comp = compositor_drops(s);
            if !comp.is_empty() {
                d.push(format!("compositor {}", comp.join(", ")));
            }
            let bpy = s
                .materials
                .iter()
                .filter(|m| m.extras.contains_key("bpy"))
                .count();
            if bpy > 0 {
                d.push(format!("Blender node extras on {}", mats(bpy)));
            }
        }
        "cycles" if toon > 0 => {
            d.push(format!("Shader to RGB toon on {} (EEVEE only)", mats(toon)));
        }
        "eevee" => {
            let of = |f: fn(&kiln_ir::Light) -> bool| -> Vec<&str> {
                let on = |o: &&kiln_ir::Object| matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Area && f(l));
                s.objects.iter().filter(on).map(|o| o.name.as_str()).collect()
            };
            for (k, names, why) in [
                ("soft", of(|l| l.soft > 0.0), "the lamp is even"),
                ("spread", of(|l| l.spread < 179f32.to_radians()), "its light goes everywhere"),
            ] {
                if !names.is_empty() {
                    d.push(format!("{k}= of {} ({why})", names.join(", ")));
                }
            }
        }
        _ => {}
    }
    d
}

/// What Blender leaves out of a material: its `jolteon_shader`.
const PROGRAMS: &str = "colour and gloss patterns";

/// `1 mat` / `3 mats`.
fn mats(n: usize) -> String {
    format!("{n} mat{}", if n == 1 { "" } else { "s" })
}

/// Compositor nodes other than Glare (Bloom) and plumbing: their short names.
fn compositor_drops(s: &Scene) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let Some(c) = s.render.extras.get("compositor") else {
        return out;
    };
    for n in c["nodes"].as_array().into_iter().flatten() {
        let ty = n["type"].as_str().unwrap_or("");
        if KEPT_NODES.contains(&ty) {
            continue;
        }
        let name = if ty == "CompositorNodeGlare" {
            let g = n["inputs"]["Type"]
                .as_str()
                .or(n["glare_type"].as_str())
                .unwrap_or("Bloom");
            if g.eq_ignore_ascii_case("bloom") {
                continue;
            }
            format!("Glare {g}")
        } else {
            ty.trim_start_matches("CompositorNode").to_string()
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// One `!` line for `mode`, or `None` when it keeps everything.
///
/// ```
/// let mut s = kiln_ir::Scene::new("s");
/// let d = std::path::Path::new(".");
/// assert_eq!(kiln_mcp::look::drops_line(&s, d, "pt", true), None);
/// s.render.look = "Punchy".into();
/// assert_eq!(kiln_mcp::look::drops_line(&s, d, "pt", true).unwrap(), "! pt drops: look Punchy; mode=blender keeps it");
/// let mut m = kiln_ir::Material::new(kiln_ir::Id(1), "m");
/// m.extras.insert("jolteon_shader".into(), "rough=rough*noise(pos)".into());
/// s.materials.push(m);
/// assert_eq!(kiln_mcp::look::drops_line(&s, d, "cycles", true).unwrap(), "! cycles drops: colour and gloss patterns on 1 mat; mode=pt keeps them");
/// let s = kiln_lang::parse("kiln 1\nscene s\nlight Panel area power=9 spread=30\n").unwrap();
/// assert_eq!(kiln_mcp::look::drops_line(&s, d, "eevee", true).unwrap(), "! eevee drops: spread= of Panel (its light goes everywhere); engine=cycles, or mode=pt, keeps it");
/// let s = kiln_lang::parse("kiln 1\nscene s\nmat m clearcoat=1 clearcoat_tex=\"a.png\" specular_tex=\"b.png\"\n").unwrap();
/// assert_eq!(kiln_mcp::look::drops_line(&s, d, "pt", true).unwrap(), "! pt drops: specular_tex on 1 mat; mode=blender keeps it");
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender lut=a.cube\n").unwrap();
/// assert_eq!(kiln_mcp::look::drops_line(&s, d, "cycles", true).unwrap(), "! cycles drops: lut=a.cube (fast and pt use it)");
/// ```
pub fn drops_line(s: &Scene, dir: &Path, mode: &str, blender: bool) -> Option<String> {
    let mut d = drops(s, dir, mode);
    if matches!(mode, "cycles" | "eevee") {
        // cover colours of copied books, uneven cloth, gloss that varies
        let n = s
            .materials
            .iter()
            .filter(|m| m.extras.contains_key("jolteon_shader"))
            .count();
        if n > 0 {
            d.push(format!("{PROGRAMS} on {}", mats(n)));
        }
    }
    if matches!(mode, "fast" | "pt") {
        // pictures that only Blender reads; their numbers count everywhere
        use kiln_ir::TexSlot as T;
        let lost = [T::Transmission, T::Specular, T::SpecularColor, T::Aniso];
        let of = |m: &&kiln_ir::Material| m.tex.iter().any(|t| lost.contains(&t.slot));
        let n = s.materials.iter().filter(of).count();
        if n > 0 {
            let used = lost.iter().filter(|l| s.materials.iter().any(|m| m.tex.iter().any(|t| t.slot == **l)));
            let keys: Vec<String> = used.map(|l| format!("{}_tex", l.key())).collect();
            d.push(format!("{} on {}", keys.join(", "), mats(n)));
        }
    }
    if d.is_empty() {
        return None;
    }
    let fix = match mode {
        // no Blender engine has the patterns, Kiln's own modes do
        "cycles" | "eevee" if d.iter().any(|x| x.starts_with(PROGRAMS)) => "; mode=pt keeps them",
        // what the other engine drops too is no reason to change to it
        "cycles" if default_engine(s) == kiln_ir::Engine::Cycles => "",
        "eevee" if drops(s, dir, "cycles").iter().any(|c| d.contains(c)) => "",
        // no Blender engine reads the table
        "cycles" | "eevee" if s.render.lut.is_some() => "",
        "cycles" => "; engine=eevee keeps it",
        "eevee" => "; engine=cycles, or mode=pt, keeps it",
        _ if blender => "; mode=blender keeps it",
        _ => "",
    };
    Some(format!("! {mode} drops: {}{fix}", d.join("; ")))
}

/// What patterns on materials cost a pt picture: its paths stop at every one of them. Measured 3 to 5 times on one card, 4 to 30
/// on another; fast takes a quarter more at most.
///
/// ```
/// let s = |t: &str| kiln_lang::parse(&format!("kiln 1\nscene s\n{t}\n")).unwrap();
/// let l = kiln_mcp::look::slow_line(&s("mat Lawn { loose() }\nmat Red base=1,0,0"), "pt").unwrap();
/// assert_eq!(l, "patterns on 1 mat: pt takes 3 times as long or more, fast hardly longer");
/// assert_eq!(kiln_mcp::look::slow_line(&s("mat Lawn { loose() }"), "fast"), None);
/// assert_eq!(kiln_mcp::look::slow_line(&s("mat Red base=1,0,0"), "pt"), None);
/// ```
pub fn slow_line(s: &Scene, mode: &str) -> Option<String> {
    let n = s.materials.iter().filter(|m| m.graph.is_some()).count();
    (n > 0 && mode == "pt").then(|| format!("patterns on {}: pt takes 3 times as long or more, fast hardly longer", mats(n)))
}

/// `scene open` lines: what Kiln pt/fast drop, and what Blender Cycles drops.
///
/// ```
/// let mut s = kiln_ir::Scene::new("s");
/// let d = std::path::Path::new(".");
/// assert!(kiln_mcp::look::open_lines(&s, d, true).is_empty());
/// s.render.look = "Punchy".into();
/// assert_eq!(kiln_mcp::look::open_lines(&s, d, false), "\n! pt/fast drop: look Punchy");
/// ```
pub fn open_lines(s: &Scene, dir: &Path, blender: bool) -> String {
    let mut t = String::new();
    let (f, p) = (drops(s, dir, "fast"), drops(s, dir, "pt"));
    let keeps = if blender {
        "; mode=blender keeps it"
    } else {
        ""
    };
    if f == p && !f.is_empty() {
        t += &format!("\n! pt/fast drop: {}{keeps}", f.join("; "));
    } else {
        for (m, d) in [("fast", &f), ("pt", &p)] {
            if !d.is_empty() {
                t += &format!("\n! {m} drops: {}{keeps}", d.join("; "));
            }
        }
    }
    if blender {
        if let Some(l) = drops_line(s, dir, "cycles", true) {
            t += "\n";
            t += &l;
        }
    }
    t
}

/// `scene open` colour line when the view transform is AgX (the IR and Blender default) and a
/// material asks for a saturated colour, which AgX renders pastel: agent test v2 K runs kept AgX
/// and got "pastel orange, not hot".
///
/// ```
/// let mut s = kiln_lang::parse("kiln 1\nscene s\nmat hot base=1,0.2,0.02\n").unwrap();
/// assert!(kiln_mcp::look::view_line(&s).unwrap().contains("look=punchy"));
/// s.render.view = "Standard".into();
/// assert_eq!(kiln_mcp::look::view_line(&s), None);
/// assert_eq!(kiln_mcp::look::view_line(&kiln_ir::Scene::new("grey")), None);
/// ```
pub fn view_line(s: &Scene) -> Option<String> {
    let f = |c: [f32; 3]| [c[0] as f64, c[1] as f64, c[2] as f64];
    let vivid = s.materials.iter().any(|m| {
        let (bs, bv) = sat_val(f([m.base[0], m.base[1], m.base[2]]));
        let (es, _) = sat_val(f(m.emit));
        (bs >= 0.6 && bv >= 0.4) || (m.emit_strength > 0.0 && es >= 0.6)
    });
    (s.render.view == "AgX" && s.render.look == "None" && vivid).then(|| {
        "look: view=AgX (default) turns bright saturated colour pastel: lower emit_strength / light power until no ! glow/tint line is left, then add bloom; look=punchy only darkens, look=contrast adds contrast; view=Standard is vivid but clips. Colours are linear, #rrggbb is sRGB.".into()
    })
}

/// `scene open` line for toon scenes whose colours display pastel. Colour numbers are linear, so
/// 0.95,0.55,0.2 shows as #f9c47c: agent test v3 K3 toon kept the start scene's numbers and the
/// judge saw washed-out colour, while A' had pushed them to saturated values (0.95,0.23,0.01).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nramp t constant 0:0.3,0.3,0.3 0.5:1,1,1\nmat a base=0.95,0.55,0.2 toon=t\nmat w base=0.95,0.95,0.9 toon=t\n").unwrap();
/// let l = kiln_mcp::look::toon_line(&s).unwrap();
/// assert!(l.contains("1 toon mats display pastel (a 0.95,0.55,0.2 = #f9c47c)"), "{l}");
/// let s = kiln_lang::parse("kiln 1\nscene s\nramp t constant 0:0.3,0.3,0.3 0.5:1,1,1\nmat a base=0.95,0.23,0.01 toon=t\n").unwrap();
/// assert_eq!(kiln_mcp::look::toon_line(&s), None);
/// ```
pub fn toon_line(s: &Scene) -> Option<String> {
    let f = |c: [f32; 4]| [c[0] as f64, c[1] as f64, c[2] as f64];
    let pastel: Vec<String> = s
        .materials
        .iter()
        .filter(|m| m.toon.is_some() && m.tex(TexSlot::Base).is_none())
        .filter_map(|m| {
            let lin = f(m.base);
            let d = lin.map(srgb);
            // meant as a colour (not white/grey), but light and greyish on screen
            (sat_val(lin).0 >= 0.3 && sat_val(d).0 < 0.55 && sat_val(d).1 > 0.5).then(|| {
                let n = |x: f64| kiln_oracle::report::num(x, 2);
                format!(
                    "{} {},{},{} = {}",
                    m.name,
                    n(lin[0]),
                    n(lin[1]),
                    n(lin[2]),
                    hex(d)
                )
            })
        })
        .collect();
    (!pastel.is_empty()).then(|| {
        format!(
            "look: colour numbers are linear: {} toon mats display pastel ({}); bold flat colour needs saturated numbers (e.g. 0.95,0.23,0.01) or #rrggbb",
            pastel.len(),
            pastel[..pastel.len().min(2)].join(", ")
        )
    })
}

/// A camera edit that sets `focus=` to a distance drops the line's `focus_obj=`, so the
/// distance takes effect (Blender ignores it while a focus object is set).
///
/// ```
/// use kiln_mcp::look::focus_switch;
/// let l = "cam C lens=50 fstop=2 focus=4 focus_obj=Bottle".to_string();
/// assert_eq!(focus_switch("cam C focus=2.5", l.clone()), "cam C lens=50 fstop=2 focus=4");
/// assert_eq!(focus_switch("cam C fstop=4", l.clone()), l);
/// assert_eq!(focus_switch("cam C focus=Glass", l.clone()), l);
/// // the last word on the focus wins
/// assert_eq!(focus_switch("cam C focus=2", "cam C sharp=Man fstop=5.6 focus=2".into()), "cam C fstop=5.6 focus=2");
/// assert_eq!(focus_switch("cam C sharp=Man", "cam C fstop=5.6 focus=2 sharp=Man".into()), "cam C fstop=5.6 sharp=Man");
/// ```
pub fn focus_switch(st: &str, merged: String) -> String {
    let toks = crate::text::tokens(st);
    if toks.first().is_none_or(|t| crate::text::keyword(&t.text) != "cam") {
        return merged;
    }
    let get = |k: &str| {
        toks.iter().filter_map(|t| crate::text::kv(&t.text)).find(|(n, _)| {
            kiln_lang::edit::canon_key("cam", n.trim_end_matches('+')).as_deref() == Some(k)
        })
    };
    let (focus, on, sharp) = (get("focus"), get("focus_obj"), get("sharp"));
    let mut gone: Vec<&str> = vec![];
    if focus.is_some_and(|f| f.1.parse::<f32>().is_ok()) && on.is_none() {
        gone.push("focus_obj");
    }
    match (focus.or(on), sharp) {
        (Some(_), None) => gone.push("sharp"),
        (None, Some((_, v))) if !v.eq_ignore_ascii_case("none") => gone.extend(["focus", "focus_obj"]),
        _ => {}
    }
    gone.iter().fold(merged, |l, k| crate::text::drop_key(&l, k, 1))
}

/// Focus distance of every camera that focuses on an object (`focus=<obj>`): the object's
/// depth along the view at the first frame. Blender follows the object itself; this keeps the
/// distance Kiln's renderers and `inspect` show in step.
///
/// ```
/// let mut s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj Box mesh=box pos=1,2,0\ncam C pos=0,-5,0 rot=90,0,0 fstop=2 focus=Box\n").unwrap();
/// kiln_mcp::look::focus_dist(&mut s, &kiln_oracle::Anim::default());
/// let c = s.objects.iter().find_map(|o| match &o.kind { kiln_ir::ObjKind::Camera(c) => Some(c), _ => None }).unwrap();
/// let d = c.dof.as_ref().unwrap();
/// assert!(d.focus_obj.is_some() && (d.focus - 7.0).abs() < 1e-4, "{}", d.focus);
/// assert!(kiln_lang::print(&s).contains("focus=7 focus_obj=Box"));
/// ```
pub fn focus_dist(s: &mut Scene, anim: &kiln_oracle::Anim) {
    let world = anim.pose(s, s.timeline.start as f32);
    for o in s.objects.iter_mut() {
        let ObjKind::Camera(c) = &mut o.kind else {
            continue;
        };
        let (Some(d), Some(m)) = (c.dof.as_mut(), world.get(&o.id)) else {
            continue;
        };
        let Some(t) = d.focus_obj.and_then(|id| world.get(&id)) else {
            continue;
        };
        // depth along the view (-Z of the camera)
        let v = [t[0][3] - m[0][3], t[1][3] - m[1][3], t[2][3] - m[2][3]];
        let z = -(v[0] * m[0][2] + v[1] * m[1][2] + v[2] * m[2][2]);
        if z > 1e-3 {
            d.focus = ((z * 1000.0).round() / 1000.0) as f32;
        }
    }
}

/// Light level a toon ramp reads (Blender Shader to RGB of the white 0.8 diffuse, as luma):
/// `(shade, full)`, the world's ambient on a face no light reaches and that plus every light on
/// a face turned to it. Suns are exact; point, spot and area lights are taken at the mean
/// position of the meshes.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nworld color=0.5,0.5,0.5 strength=1\nlight Sun sun strength=3\n").unwrap();
/// let (a, b) = kiln_mcp::look::toon_lit(&s);
/// assert!((a - 0.4).abs() < 1e-3 && (b - a - 2.4 / std::f32::consts::PI).abs() < 1e-3, "{a} {b}");
/// ```
pub fn toon_lit(s: &Scene) -> (f32, f32) {
    use std::f32::consts::PI;
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    let w = &s.world;
    let amb = 0.8 * w.strength * match kiln_io::daylight::ground(s) {
        Some(e) => e as f32 / PI,
        None if w.pictured() => 0.5,
        None => luma(w.color),
    };
    let world = kiln_oracle::Anim::default().pose(s, s.timeline.start as f32);
    let pos = |m: &Mat4| [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32];
    let ps: Vec<[f32; 3]> = s
        .objects
        .iter()
        .filter(|o| o.camera && matches!(o.kind, ObjKind::Mesh(_)))
        .filter_map(|o| world.get(&o.id).map(pos))
        .collect();
    let n = ps.len().max(1) as f32;
    let c = ps.iter().fold([0.0; 3], |a, p| {
        [a[0] + p[0] / n, a[1] + p[1] / n, a[2] + p[2] / n]
    });
    let mut key = 0.0;
    for o in &s.objects {
        let (ObjKind::Light(l), Some(m)) = (&o.kind, world.get(&o.id)) else {
            continue;
        };
        let real = kiln_io::daylight::shines(s, l, m);
        let l = real.as_ref().unwrap_or(l);
        let e = match l.kind {
            LightKind::Sun => l.power / kiln_ir::LUX_PER_W_M2 / PI,
            k => {
                let p = pos(m);
                let d2 = ((p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2))
                    .max(0.01);
                let f = if k == LightKind::Area { 1.0 } else { 0.25 };
                l.power * f / (PI * PI * d2)
            }
        };
        key += 0.8 * luma(l.rgb()) * e;
    }
    (amb, amb + key)
}

/// Stops of an `n`-band constant toon ramp for lit range `lo..hi` ([`toon_lit`]): band edges
/// split the turn from facing away to facing the light evenly, darkest band 0.3, brightest 1.
/// Edges past 1 are fine: the Blender graph scales the light level to fit the ramp.
///
/// ```
/// assert_eq!(kiln_mcp::look::toon_stops(3, 0.3, 1.2), "0:0.3,0.3,0.3 0.6:0.65,0.65,0.65 0.9:1,1,1");
/// assert_eq!(kiln_mcp::look::toon_stops(2, 0.8, 3.0), "0:0.3,0.3,0.3 1.9:1,1,1");
/// ```
pub fn toon_stops(n: u32, lo: f32, hi: f32) -> String {
    let n = n.clamp(2, 8);
    (0..n)
        .map(|i| {
            let p = if i == 0 {
                0.0
            } else {
                lo + (hi - lo) * i as f32 / n as f32
            };
            let v = kiln_oracle::report::num(0.3 + 0.7 * i as f64 / (n - 1) as f64, 3);
            format!("{}:{v},{v},{v}", kiln_oracle::report::num(p as f64, 3))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Edit statement `mat X toon=N` (N bands, 2..8): the statement with `toon=toonN`, the ramp name
/// and a `ramp toonN constant ...` line fitted to the scene's lights ([`toon_stops`]).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nworld color=0.5,0.5,0.5 strength=1\nlight Sun sun strength=3\n").unwrap();
/// let (st, name, ramp) = kiln_mcp::look::toon_preset("mat a base=1,0,0 toon=3 rim=0.3", &s).unwrap();
/// assert_eq!((st.as_str(), name.as_str()), ("mat a base=1,0,0 toon=toon3 rim=0.3", "toon3"));
/// assert!(ramp.starts_with("ramp toon3 constant 0:0.3,0.3,0.3 0.655:"), "{ramp}");
/// assert_eq!(kiln_mcp::look::toon_preset("mat a toon=ink", &s), None);
/// ```
pub fn toon_preset(st: &str, s: &Scene) -> Option<(String, String, String)> {
    let toks: Vec<&str> = st.split_whitespace().collect();
    if !matches!(toks.first(), Some(&"mat") | Some(&"material")) {
        return None;
    }
    let n: u32 = toks
        .iter()
        .find_map(|t| t.strip_prefix("toon="))?
        .parse()
        .ok()
        .filter(|n| (2..=8).contains(n))?;
    let name = format!("toon{n}");
    let st = toks
        .iter()
        .map(|t| {
            if t.starts_with("toon=") {
                format!("toon={name}")
            } else {
                t.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let (lo, hi) = toon_lit(s);
    let ramp = format!("ramp {name} constant {}", toon_stops(n, lo, hi));
    Some((st, name, ramp))
}

/// Constant toon ramps in use against the scene's light: the share of the turn toward the key
/// light each band covers, `!` when one shows under 10% (or never), with the fix. Agent test v4
/// toon: the ramp's edges (0.35, 0.7) sat so that ambient light alone passed the first, and the
/// judge saw mostly two bands.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nworld color=0.55,0.62,0.72 strength=0.6\nlight Sun sun strength=3\nramp toon constant 0:0.28,0.28,0.34 0.35:0.62,0.62,0.68 0.7:1,1,1\nmat a toon=toon\n").unwrap();
/// let t = kiln_mcp::look::toon_lines(&s);
/// assert!(t.contains("toon toon: lit 0.29 (shade)..1.06 (full light); bands 7%,46%,47%"), "{t}");
/// assert!(t.contains("! toon toon: band 1 covers 7%"), "{t}");
/// ```
pub fn toon_lines(s: &Scene) -> String {
    let (lo, hi) = toon_lit(s);
    let k = (hi - lo).max(1e-6);
    let mut out = String::new();
    for r in &s.ramps {
        if r.interp != kiln_ir::RampInterp::Constant
            || r.stops.len() < 2
            || !s.materials.iter().any(|m| m.toon == Some(r.id))
        {
            continue;
        }
        let t = |p: f32| ((p - lo) / k).clamp(0.0, 1.0);
        let cover: Vec<f32> = (0..r.stops.len())
            .map(|i| {
                let a = if i == 0 { 0.0 } else { t(r.stops[i].pos) };
                let b = r.stops.get(i + 1).map_or(1.0, |x| t(x.pos));
                (b - a).max(0.0) * 100.0
            })
            .collect();
        let n = kiln_oracle::report::num;
        out += &format!(
            "\ntoon {}: lit {} (shade)..{} (full light); bands {} of the turn toward the light",
            r.name,
            n(lo as f64, 2),
            n(hi as f64, 2),
            cover
                .iter()
                .map(|c| format!("{}%", c.round()))
                .collect::<Vec<_>>()
                .join(",")
        );
        if let Some(i) = cover.iter().position(|c| *c < 10.0) {
            out += &format!(
                "\n! toon {}: band {} covers {}% (edges {}): {} bands read as {}; `mat <name> toon={}` fits {} even bands to these lights",
                r.name,
                i + 1,
                cover[i].round(),
                r.stops
                    .iter()
                    .skip(1)
                    .map(|x| n(x.pos as f64, 2))
                    .collect::<Vec<_>>()
                    .join(","),
                r.stops.len(),
                cover.iter().filter(|c| **c >= 10.0).count(),
                r.stops.len(),
                r.stops.len()
            );
        }
    }
    out
}

/// Said with every picture: light that the scene does not ask for. In a dark plain world with polished metal every
/// shiny surface, skin and cloth too, mirrors a soft studio sky ([`Scene::reflect`]). Two copies of a scene, one with
/// `reflect=0`, differ by a whole stop in places, and without this line nothing tells why.
///
/// ```
/// let w = "kiln 1\nscene s\nworld color=0.012,0.015,0.035\nmat chrome base=0.9,0.9,0.95 metal=1 rough=0.2\n";
/// let line = |t: &str| kiln_mcp::look::studio_line(&kiln_lang::parse(t).unwrap());
/// assert!(line(w).unwrap().starts_with("! studio light added: dark world, polished metal chrome"));
/// for own in ["reflect=0", "reflect=1", "strength=100"] {
///     assert_eq!(line(&w.replace("0.035", &format!("0.035 {own}"))), None);
/// }
/// assert_eq!(line(&w.replace("rough=0.2", "rough=0.5")), None);
/// ```
pub fn studio_line(s: &Scene) -> Option<String> {
    if s.world.reflect.is_some() || s.reflect() <= 0.0 {
        return None;
    }
    let names = polished(s);
    let names = names[..names.len().min(3)].join(",");
    Some(format!("! studio light added: dark world, polished metal {names}, so all shiny surfaces mirror a soft grey sky; world reflect=0 leaves it out, reflect=1 keeps it"))
}

/// Metal that mirrors the world, by name.
fn polished(s: &Scene) -> Vec<&str> {
    let shines = |m: &&kiln_ir::Material| m.emit_strength > 0.0 && m.emit.iter().any(|&c| c > 0.0);
    s.materials.iter().filter(|m| m.metal >= 0.7 && m.rough < 0.35 && !shines(m)).map(|m| m.name.as_str()).collect()
}

/// `scene open` line when polished metal faces a dark plain world: a mirror of black renders
/// black with lit edges (agent test v3 motion: the "silver" prism read as a dark outline in both
/// K3 runs).
///
/// ```
/// let w = "kiln 1\nscene s\nworld color=0.012,0.015,0.035\nmat chrome base=0.9,0.9,0.95 metal=1 rough=0.2\n";
/// let l = kiln_mcp::look::metal_line(&kiln_lang::parse(w).unwrap()).unwrap();
/// assert!(l.contains("polished metal chrome"), "{l}");
/// let lit = w.replace("0.012,0.015,0.035", "0.5,0.5,0.5");
/// assert_eq!(kiln_mcp::look::metal_line(&kiln_lang::parse(&lit).unwrap()), None);
/// ```
pub fn metal_line(s: &Scene) -> Option<String> {
    let w = s.world.color;
    let lum = (0.2126 * w[0] + 0.7152 * w[1] + 0.0722 * w[2]) * s.world.strength;
    if s.world.pictured() || lum >= 0.05 {
        return None;
    }
    let names = polished(s);
    if names.is_empty() || s.reflect() > 0.0 && s.world.reflect.is_some() {
        return None;
    }
    let names = names[..names.len().min(3)].join(",");
    Some(if s.world.reflect.is_none() {
        format!("look: polished metal {names} would mirror the dark plain world (black with lit edges): Kiln adds a soft studio gradient seen only in reflections (world reflect=1, auto; reflect=0 turns it off)")
    } else {
        format!("look: polished metal {names} mirrors the dark world (reflect=0): it renders near black with lit edges; give it something bright to reflect: large area lights aimed at it (e.g. 3 of 200-300 W), an emissive card, world hdri= or reflect=1")
    })
}

/// `inspect what=render`: engine, resolution, the samples each Blender engine will use, colour
/// management, bloom and world, in two or three lines.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender samples=64\n").unwrap();
/// let t = kiln_mcp::look::render_info(&s);
/// assert!(t.contains("samples eevee=64 cycles=64 (set)") && t.contains("view=AgX look=None"), "{t}");
/// assert!(t.contains("pt denoise=oidn (oidn|kiln|off)"), "{t}");
/// let s = kiln_ir::Scene::new("s");
/// assert!(kiln_mcp::look::render_info(&s).contains("cycles=128 (unset: cycles uses 128) stops at noise 0.1"));
/// let s = kiln_lang::parse("kiln 1\nscene s\nmat g transmission=1\n").unwrap();
/// assert!(kiln_mcp::look::render_info(&s).contains("glass: fast and eevee trace the bent rays"));
/// ```
pub fn render_info(s: &Scene) -> String {
    let r = &s.render;
    let d = kiln_ir::Render::default();
    let unset = r.spp == d.spp && !r.spp_set;
    let cyc = if unset { 128 } else { r.spp.max(1) };
    let noise = r
        .extras
        .get("cycles")
        .and_then(|c| c.get("adaptive_threshold"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.1);
    let tl = &s.timeline;
    let lc = |x: String| x.to_lowercase();
    let mut t = format!(
        "render mode={} engine={} (render tool default here: {}) res={}x{} {}% fps={} frames={}..{}\nsamples eevee={} cycles={cyc} ({}) stops at noise {noise} (adaptive + OIDN denoise; render x={{\"cycles\":{{\"adaptive_threshold\":0.01}}}} is slower and exact); pt denoise={} (oidn|kiln|off) | view={} look={} exposure={} gamma={} transparent={}",
        lc(format!("{:?}", r.mode)),
        lc(format!("{:?}", r.engine)),
        lc(format!("{:?}", default_engine(s))),
        r.res[0],
        r.res[1],
        r.pct,
        tl.fps,
        tl.start,
        tl.end,
        r.spp.max(1),
        if unset { "unset: cycles uses 128" } else { "set" },
        r.denoise.as_str(),
        r.view,
        r.look,
        r.exposure,
        r.gamma,
        r.transparent,
    );
    match &r.bloom {
        Some(b) => {
            t += &format!(
                "\nbloom threshold={} strength={} size={}",
                b.threshold, b.strength, b.size
            )
        }
        None => t += "\nbloom off",
    }
    t += &format!(
        " | world color={:.3},{:.3},{:.3} strength={}",
        s.world.color[0], s.world.color[1], s.world.color[2], s.world.strength
    );
    if let Some(l) = view_line(s) {
        t += "\n";
        t += &l;
    }
    if s.traces_glass() {
        t += "\nglass: fast and eevee trace the bent rays, eevee reflections too (render x={\"eevee\":{\"use_raytracing\":false}} turns it off, true traces reflections in fast as well)";
    }
    t + &glow_note(s)
}

/// `!` lines for line-art strokes too thick or too thin to read: the stroke width in pixels at
/// the median in-frame object distance, and the radius that draws about 3 px. Agent test v4
/// toon: `thickness=3` (an alias of `radius`, metres) drew 3 m strokes and inked the frame black.
pub fn lineart_lines(s: &Scene, geo: &kiln_oracle::Geo, cam: &kiln_oracle::CamView) -> String {
    let mut d: Vec<f64> = (0..geo.insts.len())
        .map(|i| kiln_oracle::framing(geo, cam, i))
        .filter(|f| !f.hidden && f.frame_pct > 0.05)
        .map(|f| f.dist)
        .collect();
    if d.is_empty() || cam.ortho || s.lineart.is_empty() {
        return String::new();
    }
    d.sort_by(f64::total_cmp);
    let dist = d[d.len() / 2];
    let px_m = cam.res[0] as f64 / (2.0 * cam.half[0] * dist).max(1e-9);
    let n = |x: f64, dp| kiln_oracle::report::num(x, dp);
    let mut t = String::new();
    for la in &s.lineart {
        let px = 2.0 * la.radius as f64 * px_m;
        let good = n(1.5 / px_m, 4);
        if px > 12.0 {
            t += &format!(
                "\n! lineart {}: radius={} m draws ~{} px strokes at the subject ({} m away) and floods the frame; radius is metres, ~3 px reads as ink: radius={good}{}",
                la.name, n(la.radius as f64, 4), n(px, 0), n(dist, 1),
                crate::review::fix(&format!("lineart {} radius={good}", la.name))
            );
        } else if px < 0.8 {
            t += &format!(
                "\n! lineart {}: radius={} m draws ~{} px strokes at the subject ({} m away), too thin to show; ~3 px: radius={good}{}",
                la.name, n(la.radius as f64, 4), n(px, 1), n(dist, 1),
                crate::review::fix(&format!("lineart {} radius={good}", la.name))
            );
        }
    }
    t
}

/// `!` lines for rendered PNGs that are mostly black, blown out, very dark or flat
/// ([`kiln_oracle::frame_warning`]), at most two, so a broken look shows up in the check before
/// anyone renders a final. With line art in the scene (`ink`), also one dark tone over a quarter
/// of the frame: strokes flooding the subject (agent test v4 toon: `thickness=3` turned the
/// figure into black blobs, luma 0.13 under AgX, so not "black"). Unreadable files are skipped.
///
/// ```
/// let d = std::env::temp_dir().join(format!("kiln-frame-lines-{}", std::process::id()));
/// std::fs::create_dir_all(&d).unwrap();
/// let p = d.join("black.png");
/// let img = kiln_oracle::Image { w: 4, h: 4, rgba: [0, 0, 0, 255].repeat(16) };
/// std::fs::write(&p, kiln_mcp::backend::png_bytes(&img)).unwrap();
/// let t = kiln_mcp::look::frame_lines(&[p.clone()], false);
/// assert!(t.starts_with("\n! black.png: frame mostly black: 100% of pixels"), "{t}");
/// // half the frame one ink tone, half a lit green: a flood only when the scene has line art
/// let mut rgba = [33, 33, 36, 255].repeat(8);
/// rgba.extend([90, 160, 70, 255].repeat(8));
/// std::fs::write(&p, kiln_mcp::backend::png_bytes(&kiln_oracle::Image { w: 4, h: 4, rgba })).unwrap();
/// let t = kiln_mcp::look::frame_lines(&[p.clone()], true);
/// assert!(t.contains("50% of pixels share one dark tone (luma 0.13)"), "{t}");
/// assert_eq!(kiln_mcp::look::frame_lines(&[p], false), "");
/// ```
pub fn frame_lines(files: &[PathBuf], ink: bool) -> String {
    let mut t = String::new();
    let mut n = 0;
    for p in files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "png"))
    {
        let Some(img) = std::fs::read(p)
            .ok()
            .and_then(|b| crate::preview::decode_png(&b).ok())
        else {
            continue;
        };
        let w = kiln_oracle::frame_warning(&kiln_oracle::exposure(&img, None))
            .or_else(|| ink.then(|| ink_flood(&img)).flatten());
        if let Some(w) = w {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("frame");
            t += &format!("\n! {name}: {w}");
            n += 1;
            if n == 2 {
                break;
            }
        }
    }
    t
}

/// One dark tone (luma under 0.25) on at least 25% of the pixels.
fn ink_flood(img: &Image) -> Option<String> {
    let mut h = [0usize; 64];
    let n = img.rgba.len() / 4;
    for p in img.rgba.as_chunks::<4>().0 {
        let l = (0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64) / 255.0;
        h[((l * 63.99) as usize).min(63)] += 1;
    }
    let i = (0..16).find(|&i| h[i] * 20 >= n.max(1))?;
    let share = h[i.saturating_sub(1)..=(i + 1)].iter().sum::<usize>() as f64 / n.max(1) as f64;
    (share >= 0.25).then(|| {
        format!(
            "{}% of pixels share one dark tone (luma {:.2}): line-art strokes or a shadow flood the subject; check lineart radius",
            (share * 100.0).round(),
            (i as f64 + 0.5) / 64.0
        )
    })
}

/// Linear to sRGB display value (0..1).
/// sRGB-encoded 0..1 to linear.
pub fn lin(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// `#rrggbb` of a display colour (0..1).
///
/// ```
/// assert_eq!(kiln_mcp::look::hex([1.0, 0.5, 0.0]), "#ff8000");
/// ```
pub fn hex(c: [f64; 3]) -> String {
    let b = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c[0]), b(c[1]), b(c[2]))
}

/// HSV saturation and value of a display colour.
///
/// ```
/// assert_eq!(kiln_mcp::look::sat_val([1.0, 0.5, 0.0]), (1.0, 1.0));
/// assert_eq!(kiln_mcp::look::sat_val([0.0, 0.0, 0.0]), (0.0, 0.0));
/// ```
pub fn sat_val(c: [f64; 3]) -> (f64, f64) {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    (if mx > 0.0 { (mx - mn) / mx } else { 0.0 }, mx)
}

/// Mean display colour (0..1) of `img` at the sample points `(u, v)`.
///
/// ```
/// let i = kiln_mcp::backend::ramp(4, 3);
/// let c = kiln_mcp::look::mean_rgb(&i, &[(0.5, 0.0), (0.5, 0.99)]).unwrap();
/// assert!((c[0] - 0.5).abs() < 0.01);
/// assert!(kiln_mcp::look::mean_rgb(&i, &[]).is_none());
/// ```
pub fn mean_rgb(img: &Image, pts: &[(f64, f64)]) -> Option<[f64; 3]> {
    if pts.is_empty() || img.w == 0 || img.h == 0 {
        return None;
    }
    let mut s = [0f64; 3];
    for &(u, v) in pts {
        let x = ((u * img.w as f64) as u32).min(img.w - 1);
        let y = ((v * img.h as f64) as u32).min(img.h - 1);
        let k = ((y * img.w + x) * 4) as usize;
        for (c, a) in s.iter_mut().enumerate() {
            *a += img.rgba[k + c] as f64 / 255.0;
        }
    }
    let n = pts.len() as f64;
    Some([s[0] / n, s[1] / n, s[2] / n])
}

/// The base colour an object's first material asks for: display sRGB, and whether a texture or
/// emission drives it instead.
pub fn base_color(s: &Scene, id: kiln_ir::Id) -> Option<([f64; 3], &'static str)> {
    let o = s.object(id)?;
    let kiln_ir::ObjKind::Mesh(_) = &o.kind else {
        return None;
    };
    let mat = s.obj_mats(o).first().and_then(|m| s.material(*m))?;
    Some(mat_base(mat))
}

/// [`base_color`] of one material: sRGB base colour and a kind note.
fn mat_base(mat: &kiln_ir::Material) -> ([f64; 3], &'static str) {
    let c = [mat.base[0], mat.base[1], mat.base[2]].map(|x| srgb(x as f64));
    let note = if mat.toon.is_some() {
        " toon"
    } else if mat.emit_strength > 0.0 && mat.emit.iter().any(|e| *e > 0.0) {
        " emit"
    } else if mat.graph.as_ref().is_some_and(|g| g.out("base").is_some()) {
        " graph"
    } else if mat.tex(TexSlot::Base).is_some() {
        " tex"
    } else if mat.transmission > 0.5 {
        " glass"
    } else {
        ""
    };
    (c, note)
}

/// `col base=#.. rendered=#.. sat a>b`, plus `! washed out`, `! dark` or `! blown` when the
/// rendered colour lost what the material asks for.
///
/// ```
/// let l = kiln_mcp::look::color_part(Some(([0.8, 0.1, 0.1], "")), Some([0.6, 0.5, 0.5]));
/// assert_eq!(l, "col base=#cc1a1a rendered=#998080 sat .88>.17 ! washed out");
/// let l = kiln_mcp::look::color_part(Some(([0.9, 0.9, 0.9], " glass")), Some([0.03, 0.03, 0.04]));
/// assert!(l.ends_with("! dark"));
/// let l = kiln_mcp::look::color_part(Some(([0.9, 0.9, 0.9], " graph")), Some([0.03, 0.03, 0.04]));
/// assert!(!l.contains('!'));
/// ```
pub fn color_part(base: Option<([f64; 3], &str)>, rendered: Option<[f64; 3]>) -> String {
    let Some(r) = rendered else {
        return "col not visible".into();
    };
    let (rs, rv) = sat_val(r);
    let mut t = String::from("col");
    let mut flag = "";
    if let Some((b, note)) = base {
        let (bs, bv) = sat_val(b);
        t += &format!(" base={}{note}", hex(b));
        t += &format!(" rendered={} sat {}>{}", hex(r), frac(bs), frac(rs));
        // a graph has colours of its own
        let told = note != " graph";
        if told && bs >= 0.25 && rs < 0.65 * bs {
            flag = " ! washed out";
        } else if told && rv < 0.12 && bv >= 0.3 {
            flag = " ! dark";
        }
    } else {
        t += &format!(" rendered={} sat {}", hex(r), frac(rs));
    }
    if flag.is_empty() && rv > 0.96 && rs < 0.1 {
        flag = " ! blown";
    }
    t + flag
}

/// `.25` style two-digit fraction.
fn frac(x: f64) -> String {
    let v = (x.clamp(0.0, 1.0) * 100.0).round() as u32;
    if v >= 100 {
        "1".into()
    } else {
        format!(".{v:02}")
    }
}

/// `pos=x,y,z rot=rx,ry,rz` (metres, degrees XYZ) of a world matrix, plus `scale=` when it is
/// not 1 (one number when uniform).
///
/// ```
/// use kiln_ir::math::{euler_to_quat, trs_to_mat4};
/// let m = trs_to_mat4([1.0, 2.0, 3.0], euler_to_quat([0.0, 0.0, std::f64::consts::FRAC_PI_2]), [1.0; 3]);
/// assert_eq!(kiln_mcp::look::pose(&m), "pos=1,2,3 rot=0,0,90");
/// let m = trs_to_mat4([0.0; 3], euler_to_quat([0.0; 3]), [0.5; 3]);
/// assert_eq!(kiln_mcp::look::pose(&m), "pos=0,0,0 rot=0,0,0 scale=0.5");
/// ```
pub fn pose(m: &Mat4) -> String {
    let (t, q, s) = mat4_decompose(m);
    let e = quat_to_euler(q).map(|r| r.to_degrees());
    let n = |x: f64, d: usize| kiln_oracle::report::num(x, d);
    let mut out = format!(
        "pos={},{},{} rot={},{},{}",
        n(t[0], 2),
        n(t[1], 2),
        n(t[2], 2),
        n(e[0], 0),
        n(e[1], 0),
        n(e[2], 0)
    );
    let sc: Vec<String> = s.iter().map(|x| n(*x, 2)).collect();
    if sc.iter().any(|x| x != "1") {
        if sc.iter().all(|x| *x == sc[0]) {
            out += &format!(" scale={}", sc[0]);
        } else {
            out += &format!(" scale={}", sc.join(","));
        }
    }
    out
}

/// Poses over several frames, each after the first cut to the `key=` parts that changed (`=`
/// when nothing did), so a page holds more objects.
///
/// ```
/// let p = |s: &str| s.to_string();
/// let d = kiln_mcp::look::pose_deltas(&[p("pos=0,0,1 rot=0,0,0"), p("pos=0,0,2 rot=0,0,0"), p("pos=0,0,2 rot=0,0,0 scale=2"), p("pos=0,0,2 rot=0,0,0")]);
/// assert_eq!(d, ["pos=0,0,1 rot=0,0,0", "pos=0,0,2", "scale=2", "scale=1"]);
/// ```
pub fn pose_deltas(each: &[String]) -> Vec<String> {
    let parts = |s: &str| -> Vec<(String, String)> {
        s.split(' ')
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    let mut out = vec![];
    for (i, cur) in each.iter().enumerate() {
        if i == 0 {
            out.push(cur.clone());
            continue;
        }
        let (prev, now) = (parts(&each[i - 1]), parts(cur));
        let mut d: Vec<String> = now
            .iter()
            .filter(|kv| !prev.contains(kv))
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        // a part that went back to its default (scale 1) disappears from the pose string
        for (k, _) in &prev {
            if k == "scale" && !now.iter().any(|(n, _)| n == k) {
                d.push("scale=1".into());
            }
        }
        out.push(if d.is_empty() {
            "=".into()
        } else {
            d.join(" ")
        });
    }
    out
}

/// Light reaching the subject from each light: `(name, linear colour, power, level)`, where
/// `level` is the brightness a white diffuse surface at the mesh centre shows (the same
/// estimate as [`toon_lit`]: sun `power / LUX_PER_W_M2 / pi`, area `power / (pi^2 d^2)`,
/// point and spot a quarter of that).
fn light_levels(s: &Scene) -> Vec<(String, [f32; 3], f32, f32)> {
    use std::f32::consts::PI;
    let world = kiln_oracle::Anim::default().pose(s, s.timeline.start as f32);
    let pos = |m: &Mat4| [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32];
    let ps: Vec<[f32; 3]> = s
        .objects
        .iter()
        .filter(|o| o.camera && matches!(o.kind, ObjKind::Mesh(_)))
        .filter_map(|o| world.get(&o.id).map(pos))
        .collect();
    let n = ps.len().max(1) as f32;
    let c = ps.iter().fold([0.0; 3], |a, p| {
        [a[0] + p[0] / n, a[1] + p[1] / n, a[2] + p[2] / n]
    });
    let mut v = Vec::new();
    for o in &s.objects {
        let (ObjKind::Light(l), Some(m)) = (&o.kind, world.get(&o.id)) else {
            continue;
        };
        let real = kiln_io::daylight::shines(s, l, m);
        let l = real.as_ref().unwrap_or(l);
        let e = match l.kind {
            LightKind::Sun => l.power / kiln_ir::LUX_PER_W_M2 / PI,
            k => {
                let p = pos(m);
                let d2 = ((p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2))
                    .max(0.01);
                let f = if k == LightKind::Area { 1.0 } else { 0.25 };
                l.power * f / (PI * PI * d2)
            }
        };
        v.push((o.name.clone(), l.rgb(), l.power, e));
    }
    v
}

/// The key=value that sets light `name` to IR power `p`: `strength=` (Blender W/m²) for a sun,
/// which refuses `power=`, else `power=` (v9 replay: tint fixes said `light Sun power=1287.97`).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nlight S sun strength=4\nlight A area power=50\n").unwrap();
/// assert_eq!(kiln_mcp::look::power_kv(&s, "S", 2732.0), "strength=4");
/// assert_eq!(kiln_mcp::look::power_kv(&s, "A", 120.5), "power=120.5");
/// ```
pub fn power_kv(s: &Scene, name: &str, p: f32) -> String {
    let sun = s.objects.iter().any(|o| {
        o.name == name && matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun)
    });
    if sun {
        format!("strength={}", kiln_lang::num::fmt_sun(p))
    } else {
        format!("power={}", kiln_oracle::report::num(p as f64, 2))
    }
}

/// `inspect what=mat [sel=]`: each material's `.kiln` line (sel: material or object names,
/// comma separated); toon materials also their ramp, how Blender builds them and the band
/// coverage. Agent test v7 toon: 5 bpy runs read node trees to learn this.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nramp t constant 0:0.2,0.2,0.2,1 0.5:1,1,1,1\nmat a base=1,0,0 toon=t\nmat b base=0,1,0\nmesh m cube\nobj O mesh=m mat=a\n").unwrap();
/// let t = kiln_mcp::look::mat_info(&s, Some("O"));
/// assert!(t.starts_with("mat a ") && t.contains("\nramp t ") && t.contains("Shader to RGB"), "{t}");
/// assert!(!t.contains("mat b"), "{t}");
/// ```
pub fn mat_info(s: &Scene, sel: Option<&str>) -> String {
    let txt = kiln_lang::print(s);
    let line = |kw: &str, name: &str| {
        txt.lines()
            .find(|l| {
                let w: Vec<String> = crate::text::tokens(l).into_iter().map(|t| t.text).collect();
                w.first().map(|x| x.as_str()) == Some(kw)
                    && w.get(1).map(|x| crate::text::unquote(x)) == Some(name.to_string())
            })
            .map(str::to_string)
    };
    let mut ids: Vec<kiln_ir::Id> = vec![];
    match sel {
        None => ids.extend(s.materials.iter().map(|m| m.id)),
        Some(q) => {
            for n in q.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                if let Some(m) = s.materials.iter().find(|m| m.name == n) {
                    ids.push(m.id);
                } else if let Some(o) = s.objects.iter().find(|o| o.name == n) {
                    ids.extend(s.obj_mats(o));
                }
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    ids.retain(|i| seen.insert(*i));
    let toon = toon_lines(s);
    let mut out = vec![];
    for id in ids.iter().take(16) {
        let Some(m) = s.material(*id) else { continue };
        out.extend(line("mat", &m.name));
        if let Some(r) = m.toon.and_then(|r| s.ramps.iter().find(|x| x.id == r)) {
            out.extend(line("ramp", &r.name));
            out.push(format!(
                "  blender: Diffuse BSDF -> Shader to RGB -> ramp {} ({:?}) -> x base -> Emission; EEVEE only, the bands follow the lights' level on the surface",
                r.name, r.interp
            ));
            out.extend(
                toon.lines()
                    .filter(|l| l.contains(&format!(" {}:", r.name)))
                    .map(str::to_string),
            );
        }
    }
    if ids.len() > 16 {
        out.push(format!("+{} more (sel= to pick)", ids.len() - 16));
    }
    if out.is_empty() {
        return "no materials match (sel: material or object names)".into();
    }
    out.join("\n")
}

/// The colour as picked (sRGB encoding of a linear colour scaled to max 1): what Standard view
/// shows below clipping, the reference a display colour is compared to.
fn picked(c: [f32; 3]) -> [f64; 3] {
    let m = c[0].max(c[1]).max(c[2]).max(1e-6) as f64;
    [
        srgb(c[0] as f64 / m),
        srgb(c[1] as f64 / m),
        srgb(c[2] as f64 / m),
    ]
}

/// When `view(c * k)` keeps under 60% of the picked saturation of `c` (itself at least `min`): the shown hex and
/// saturation, plus the largest `k * 0.85^i` that keeps 85% of it (its hex and saturation).
type Pastel = (String, f64, f64, Option<(f32, String, f64)>);
fn pastel(view: &dyn Fn([f32; 3]) -> [f32; 3], c: [f32; 3], k: f32, min: f64) -> Option<Pastel> {
    let (ps, _) = sat_val(picked(c));
    let show = |k: f32| {
        let d = view([c[0] * k, c[1] * k, c[2] * k]);
        let d = [d[0] as f64, d[1] as f64, d[2] as f64];
        (hex(d), sat_val(d).0)
    };
    let (h, s) = show(k);
    if ps < min || s >= 0.6 * ps {
        return None;
    }
    let fix = (1..40).map(|i| k * 0.85f32.powi(i)).find_map(|k2| {
        let (h2, s2) = show(k2);
        (s2 >= 0.85 * ps).then_some((k2, h2, s2))
    });
    Some((h, s, ps, fix))
}

/// `!` lines for saturated light that the view shows pastel: an emissive material seen straight
/// on (`emit * emit_strength`), or a coloured light on a mid-grey surface at the scene centre
/// ([`light_levels`]), whose displayed saturation falls under 60% of the picked colour's. AgX
/// (Blender `config.ocio` "AgX Base": log2 encoding, then `AgX_Base_sRGB.cube`) runs bright
/// channels together toward white, so more strength makes a hue paler, not stronger. Agent test v5
/// motion: K5 `emit=1,0.32,0.04 emit_strength=2.2` showed #e6b38b, judged "pale peach"; A'
/// went to strength 0.35 (#9c4f03) with Glare for the glow. `view` maps scene-linear to display
/// (see `agx_view`). The fix keeps 85% of the picked saturation.
///
/// ```
/// // a toy view that runs channels toward white above 0.5, as AgX does
/// let v = |c: [f32; 3]| {
///     let m = c[0].max(c[1]).max(c[2]);
///     let w = ((m - 0.5) / m.max(1e-6)).clamp(0.0, 1.0);
///     c.map(|x| (x + (m - x) * w).min(1.0))
/// };
/// let s = kiln_lang::parse("kiln 1\nscene s\nmat hot emit=1,0.3,0.04 emit_strength=3\nmat dim emit=1,0.3,0.04 emit_strength=0.4\nmat grey emit=1,1,1 emit_strength=9\n").unwrap();
/// let t = kiln_mcp::look::glow_lines(&s, &v);
/// assert!(t.starts_with("\n! mat hot glow shows #"), "{t}");
/// assert!(t.contains("emit_strength="), "{t}");
/// assert!(!t.contains("dim") && !t.contains("grey"), "{t}");
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh m cube\nobj o mesh=m\nlight R area power=4000 color=1,0.1,0.1 pos=0,-2,2\nlight W area power=4000 pos=0,2,2\n").unwrap();
/// let t = kiln_mcp::look::glow_lines(&s, &v);
/// // the tint never reads at this level and a cut past half the power is not offered
/// assert!(t.contains("! light R tint shows #") && !t.contains("power="), "{t}");
/// assert!(!t.contains("light W"), "{t}");
/// ```
pub fn glow_lines(s: &Scene, view: &dyn Fn([f32; 3]) -> [f32; 3]) -> String {
    let mut t = String::new();
    let num = |x: f32| kiln_oracle::report::num(x as f64, 2);
    for m in &s.materials {
        if m.emit_strength <= 0.0 {
            continue;
        }
        if let Some((h, sat, ps, fix)) = pastel(view, m.emit, m.emit_strength, 0.4) {
            t += &format!(
                "\n! mat {} glow shows {h} (sat {} of {}): AgX turns bright saturated light pastel",
                m.name,
                frac(sat),
                frac(ps)
            );
            if let Some((k, h2, s2)) = fix {
                t += &format!(
                    "; emit_strength={} shows {h2} (sat {}), add glow with bloom{}",
                    num(k),
                    frac(s2),
                    crate::review::fix(&format!("mat {} emit_strength={}", m.name, num(k)))
                );
            }
        }
    }
    for (name, rgb, power, e) in light_levels(s) {
        let Some((h, sat, ps, fix)) = pastel(view, rgb, 0.5 * e, 0.1) else {
            continue;
        };
        // a tint that reads on grey passes whatever was picked (K8: fixes aimed at 60% of the
        // picked saturation and ratcheted to orange, `color=1,0.53,0.08`; agents kept "warm, not
        // orange" and left the item open at every final)
        if sat < TINT_READS {
            t += &format!(
                "\n! light {name} tint shows {h} on mid grey (sat {} of {}): too bright to keep its colour",
                frac(sat),
                frac(ps)
            );
            // a richer colour first: cutting power darkens the frame (agent test v6 character
            // cut key 600->170 and fill 250->60, judged "moody", lights "hard to see")
            let mut mark = String::new();
            if let Some((c2, h3, s3)) = richer(view, rgb, 0.5 * e, ps) {
                let c2: Vec<String> = c2.iter().map(|x| num(*x)).collect();
                t += &format!(
                    "; color={} shows {h3} (sat {}) at this power",
                    c2.join(","),
                    frac(s3)
                );
                mark = crate::review::fix(&format!("light {name} color={}", c2.join(",")));
            }
            // a power cut only down to half: K8 cut a sun 10 -> 2 "would make the sunlight
            // disappear" (product r1) and was never applied
            if let Some((k, h2, s2)) = fix.filter(|f| f.0 >= 0.25 * e) {
                let p = power_kv(s, &name, sig3(power * k / (0.5 * e)));
                t += &format!("; or {p} shows {h2} (sat {})", frac(s2));
                if mark.is_empty() {
                    mark = crate::review::fix(&format!("light {name} {p}"));
                }
            }
            t += &mark;
        }
    }
    t
}

/// Displayed saturation on mid grey at which a light's tint reads as a tint (warm, cool), and
/// the most a tint fix aims for: a tint fix lands at 0.10..0.11, not at the picked colour's 85%.
const TINT_READS: f64 = 0.10;

/// `x` to 3 significant digits (fix values: K8 offered `strength=1.9687445`).
fn sig3(x: f32) -> f32 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let m = 10f32.powi(2 - x.abs().log10().floor() as i32);
    (x * m).round() / m
}

/// The scene's view as a function of one scene-linear colour: AgX from Blender's own LUT
/// (`kiln_cycles::color::View`, checked against OCIO) with the scene's exposure and gamma.
/// `None` for other views (Standard clips instead of turning pastel) or without Blender's
/// `config.ocio` (`KILN_OCIO`).
#[cfg(feature = "bridge")]
fn agx_view(s: &Scene) -> Option<kiln_cycles::color::View> {
    if s.render.view != "AgX" {
        return None;
    }
    let ocio = kiln_bridge::cycles_cfg(Path::new(".")).ocio;
    kiln_cycles::color::View::new("AgX", "None", s.render.exposure, s.render.gamma, &ocio).ok()
}

/// [`glow_lines`] through [`agx_view`]; empty without the bridge feature or Blender's config.
pub(crate) fn glow_note(s: &Scene) -> String {
    #[cfg(feature = "bridge")]
    if let Some(v) = agx_view(s) {
        return glow_lines(s, &|c| v.apply(c));
    }
    let _ = s;
    String::new()
}

/// Colour management of a render, for [`crate::jobs::Jobs::view_change`].
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender look=punchy\n").unwrap();
/// assert_eq!(kiln_mcp::look::view_key(&s)[1], ("look", "AgX - Punchy".to_string()));
/// ```
pub fn view_key(s: &Scene) -> Vec<(&'static str, String)> {
    let r = &s.render;
    vec![
        ("view", r.view.clone()),
        ("look", r.look.clone()),
        ("exposure", kiln_oracle::report::num(r.exposure as f64, 3)),
        ("gamma", kiln_oracle::report::num(r.gamma as f64, 3)),
    ]
}

/// A mesh in view: name, base colour ([`base_color`]) and visible sample points (u, v).
pub type Probe = (String, Option<([f64; 3], &'static str)>, Vec<(f64, f64)>);

/// The meshes in view at one frame (at least 0.5% of it), largest on screen first, at most 8.
/// A mesh with several materials gives one probe per material in view (`Obj/mat`), so a shirt
/// and trousers on one body mesh are not averaged into one colour.
pub(crate) fn probes(s: &Scene, geo: &kiln_oracle::Geo, cam: &kiln_oracle::CamView) -> Vec<Probe> {
    let mut v: Vec<(f64, Probe)> = Vec::new();
    for i in 0..geo.insts.len() {
        let f = kiln_oracle::framing(geo, cam, i);
        let k = &geo.insts[i];
        if f.frame_pct < 0.5 || f.samples.is_empty() {
            continue;
        }
        let mats = s.object(k.id).map(|o| s.obj_mats(o)).unwrap_or_default();
        if mats.len() < 2 {
            v.push((
                f.frame_pct,
                (k.name.clone(), base_color(s, k.id), f.samples),
            ));
            continue;
        }
        // An inverted-hull outline's ink slot is back-face culled: the camera sees the body
        // through it, so the ray skips it (K6 toon: rows read `Cube/ink: red`).
        let ink = s.object(k.id).and_then(|o| match &o.kind {
            kiln_ir::ObjKind::Mesh(mi) => mi.outline.as_ref().and_then(|ol| ol.ink),
            _ => None,
        });
        let skip = |slot: usize| ink.is_some() && mats.get(slot).copied() == ink;
        let mut by: std::collections::BTreeMap<usize, Vec<(f64, f64)>> = Default::default();
        for &(u, w) in &f.samples {
            if let Some(slot) = slot_at(k, cam, u, w, &skip) {
                by.entry(slot).or_default().push((u, w));
            }
        }
        let n = f.samples.len() as f64;
        for (slot, pts) in by {
            let Some(m) = mats.get(slot).and_then(|m| s.material(*m)) else {
                continue;
            };
            let pct = f.frame_pct * pts.len() as f64 / n;
            if pct >= 0.2 && pts.len() >= 3 {
                v.push((
                    pct,
                    (format!("{}/{}", k.name, m.name), Some(mat_base(m)), pts),
                ));
            }
        }
    }
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v.into_iter().take(8).map(|x| x.1).collect()
}

/// Plain name of a display colour (0..1 sRGB): lightness, then grey or a hue, "pale" when
/// washed out, "brown" for a dark orange.
///
/// ```
/// use kiln_mcp::look::color_name;
/// assert_eq!(color_name([0.9, 0.70, 0.545]), "pale orange");
/// assert_eq!(color_name([0.56, 0.56, 0.58]), "mid grey");
/// assert_eq!(color_name([0.2, 0.2, 0.22]), "dark grey");
/// assert_eq!(color_name([0.61, 0.31, 0.01]), "orange");
/// assert_eq!(color_name([0.35, 0.2, 0.08]), "brown");
/// assert_eq!(color_name([0.05, 0.25, 0.85]), "blue");
/// ```
pub fn color_name(c: [f64; 3]) -> String {
    let (s, v) = sat_val(c);
    let mn = c[0].min(c[1]).min(c[2]);
    let l = (v + mn) / 2.0;
    if s < 0.15 {
        return match l {
            l if l < 0.1 => "black".into(),
            l if l > 0.92 => "white".into(),
            l if l < 0.33 => "dark grey".into(),
            l if l > 0.7 => "light grey".into(),
            _ => "mid grey".into(),
        };
    }
    let (r, g, b) = (c[0], c[1], c[2]);
    let d = v - mn;
    let h = if v == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if v == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let hue = match h {
        h if !(15.0..345.0).contains(&h) => "red",
        h if h < 45.0 => {
            if v < 0.45 {
                "brown"
            } else {
                "orange"
            }
        }
        h if h < 70.0 => "yellow",
        h if h < 160.0 => "green",
        h if h < 200.0 => "cyan",
        h if h < 255.0 => "blue",
        h if h < 290.0 => "purple",
        _ => "pink",
    };
    let tone = if s < 0.45 && l > 0.5 {
        "pale "
    } else if l < 0.2 && hue != "brown" {
        "dark "
    } else {
        ""
    };
    format!("{tone}{hue}")
}

/// The "as rendered" block of a final video: each probe's mean colour in the still at `frame`
/// ([`color_part`] and [`color_name`]), then a brief check. Agent test v5: K5 character r2 shipped
/// after 3 renders, saying the start scene "already matched the brief" (:66), with trousers judged
/// "light grey, not dark"; A' rendered 10-19 times per video and darkened them (:271).
///
/// ```
/// let i = kiln_mcp::backend::ramp(4, 3);
/// let p = vec![("Box".to_string(), None, vec![(0.5, 0.0), (0.5, 0.99)])];
/// let t = kiln_mcp::look::as_rendered(&i, &p, 30);
/// assert!(t.starts_with("\nas rendered, frame 30, largest first:\n  Box: "), "{t}");
/// assert!(t.contains(", col rendered=#"), "{t}");
/// assert!(t.contains("! before you finish"), "{t}");
/// assert_eq!(kiln_mcp::look::as_rendered(&i, &[], 30), "");
/// ```
pub fn as_rendered(img: &Image, probes: &[Probe], frame: i32) -> String {
    let mut t = String::new();
    for (name, base, pts) in probes {
        let r = mean_rgb(img, pts);
        let nm = r.map(color_name).unwrap_or_default();
        t += &format!("\n  {name}: {nm}, {}", color_part(*base, r));
    }
    if t.is_empty() {
        return t;
    }
    format!("\nas rendered, frame {frame}, largest first:{t}\n! before you finish: hold each colour, size, motion and camera word of the brief against these and the stills; fix what differs")
}

/// Material slot under screen point (u, v) of instance `k`: the triangle a camera ray hits first.
fn slot_at(
    k: &kiln_oracle::Inst,
    cam: &kiln_oracle::CamView,
    u: f64,
    v: f64,
    skip: &dyn Fn(usize) -> bool,
) -> Option<usize> {
    use kiln_oracle::geo::{xdir, xform};
    let (o, d) = cam.ray(u, v);
    let (lo, ld) = (xform(&k.inv, o), xdir(&k.inv, d));
    let tris = &k.mesh.tris;
    k.mesh
        .bvh()
        .ray(lo, ld, f32::MAX, &mut |i, tm| {
            if skip(k.mesh.prim[i] as usize) {
                return None;
            }
            kiln_oracle::bvh::ray_tri(lo, ld, &tris[i], tm)
        })
        .map(|(i, _)| k.mesh.prim[i] as usize)
}

#[cfg(all(test, feature = "bridge"))]
mod agx_tests {
    /// Applying a tint line's `color=` fix clears that light's line through Blender's AgX (v9
    /// replay of K7 product: each fix raised the next line's bar, 1,0.86,0.7 -> .. -> 1,0.18,0).
    #[test]
    fn tint_color_fix_settles() {
        let base = "kiln 1\nscene s\nmesh m cube\nobj o mesh=m\n";
        if super::agx_view(&kiln_lang::parse(base).unwrap()).is_none() {
            kiln_skip::skip("no Blender config.ocio");
            return;
        }
        let mut tried = 0;
        for col in ["1,0.86,0.7", "1,0.8,0.62", "0.55,0.72,1", "1,0.7,0.45"] {
            for p in [60, 120, 250, 500, 1000] {
                let src = format!("{base}light R area power={p} color={col} pos=0,-2,2\n");
                let t = super::glow_note(&kiln_lang::parse(&src).unwrap());
                let Some(c) = t
                    .split("⟨fix light R color=")
                    .nth(1)
                    .and_then(|x| x.split('⟩').next())
                else {
                    continue;
                };
                tried += 1;
                let s2 =
                    kiln_lang::parse(&src.replace(&format!("color={col}"), &format!("color={c}")))
                        .unwrap();
                let t2 = super::glow_note(&s2);
                assert!(!t2.contains("light R"), "{col} p={p}: {t}\nafter: {t2}");
            }
        }
        assert!(tried > 0, "no colour fix offered");
    }

    /// K5 motion r2 title through Blender's own AgX LUT: the hex OCIO gives (#e6b38b), and a
    /// lower strength that keeps the orange. Skips without Blender's colour config.
    #[test]
    fn k5_title_glow_matches_ocio() {
        let s = kiln_lang::parse(
            "kiln 1\nscene s\nmat title_emit base=1,0.3,0.04 emit=1,0.32,0.04 emit_strength=2.2\n",
        )
        .unwrap();
        if super::agx_view(&s).is_none() {
            kiln_skip::skip("no Blender config.ocio");
            return;
        }
        let t = super::glow_note(&s);
        assert!(
            t.contains("title_emit glow shows #e6b38b (sat .40 of .78)"),
            "{t}"
        );
        assert!(t.contains("emit_strength=0.71"), "{t}");
    }
}

/// A more saturated version of light colour `c` (spread from its mean, brightest channel kept)
/// whose view at level `k` reads as a tint ([`TINT_READS`]): the tint fix that keeps the light's
/// power and the hue the agent picked, as mild as passes.
fn richer(
    view: &dyn Fn([f32; 3]) -> [f32; 3],
    c: [f32; 3],
    k: f32,
    ps: f64,
) -> Option<([f32; 3], String, f64)> {
    let l = (c[0] + c[1] + c[2]) / 3.0;
    let top = c[0].max(c[1]).max(c[2]);
    (1..=24).find_map(|i| {
        let a = 1.0 + 0.25 * i as f32;
        let c2 = c.map(|x| (l + (x - l) * a).max(0.0));
        let m = c2[0].max(c2[1]).max(c2[2]).max(1e-6);
        let c2 = c2.map(|x| x / m * top);
        let d = view([c2[0] * k, c2[1] * k, c2[2] * k]);
        let d = [d[0] as f64, d[1] as f64, d[2] as f64];
        let sv = sat_val(d).0;
        // the least spread that reads as a tint (or keeps 85% of a faint pick): it passes the
        // check, which takes TINT_READS whatever the new colour's own saturation, so it settles
        let want = (0.85 * ps).clamp(TINT_READS + 0.005, TINT_READS + 0.01);
        (sv >= want).then(|| (c2, hex(d), sv))
    })
}

// ---------------------------------------------------------------- look presets

/// Look presets an agent gets without asking ([`preset_stmts`]): the default-recipe steps Kiln can
/// do today, with the values 3D artists use (docs/LOOKS.md). `none` turns them off.
/// `cinematic` is `realistic` plus a graded, lens-like picture ([`kiln_lang::looks::cinematic`]).
pub const LOOKS: [&str; 4] = ["realistic", "cinematic", "toon", "none"];

/// Sun colour temperature: warm key (sky fill is cool, [`SKY_K`]).
pub const SUN_K: f32 = 5000.0;
/// World fill colour temperature: cool sky, about 8000 K or higher.
pub const SKY_K: f32 = 8000.0;
/// Sun angular diameter, degrees: a soft penumbra (Blender's default 0.526° reads pin-sharp).
pub const SUN_ANGLE: f32 = 2.0;
/// Gloss that is never one flat value and copies that are never quite the same (native fast + pt; Blender leaves it out).
pub const VARY: &str = "vary=1";
/// Water: IOR 1.3333, transmission 0.985, low roughness.
pub const WATER: [(&str, &str); 3] = [
    ("ior", "1.333"),
    ("transmission", "0.985"),
    ("rough", "0.05"),
];
/// Camera f-stop when a focus is set (general purpose; 3-5.6 portrait, 11 city, 24 landscape).
pub const FSTOP: f32 = 5.6;
/// Toon ramp and outline ink names the preset adds.
pub const TOON_RAMP: &str = "looktoon";
pub const TOON_INK: &str = "lookink";
/// Toon shadow colour (linear): lavender #E7DDF3 at 55%, never black or grey.
pub const TOON_SHADOW: [f32; 3] = [0.44, 0.398, 0.493];
/// Inverted-hull outline: 2 mm (on a 1 m subject), warm brown ink #90766F, not black.
pub const OUTLINE: f32 = 0.002;
pub const INK: &str = "#90766F";
/// Toon rim band width and toon saturation (Standard view makes colour stronger).
pub const RIM: f32 = 0.2;
pub const TOON_SAT: f32 = 0.75;

const WATER_WORDS: [&str; 7] = ["water", "sea", "ocean", "lake", "pool", "river", "pond"];
const LEAF_WORDS: [&str; 9] = [
    "leaf", "leaves", "fern", "grass", "foliage", "plant", "bush", "ivy", "frond",
];

/// The look preset in force: `extra look "<name>"` when set, else `toon` for a scene with toon
/// materials or outlines and `realistic` otherwise. The bool says whether it was set.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\n").unwrap();
/// assert_eq!(kiln_mcp::look::look_of(&s), ("realistic", false));
/// let s = kiln_lang::parse("kiln 1\nscene s\nextra look \"none\"\n").unwrap();
/// assert_eq!(kiln_mcp::look::look_of(&s), ("none", true));
/// ```
pub fn look_of(s: &Scene) -> (&'static str, bool) {
    if let Some(v) = s.extras.get("look").and_then(|v| v.as_str()) {
        if let Some(l) = LOOKS.iter().find(|l| l.eq_ignore_ascii_case(v)) {
            return (l, true);
        }
    }
    let toon = s.materials.iter().any(|m| m.toon.is_some())
        || s.objects
            .iter()
            .any(|o| matches!(&o.kind, ObjKind::Mesh(m) if m.outline.is_some()));
    (if toon { "toon" } else { "realistic" }, false)
}

/// After the first finished picture of a new scene, once: new scenes are fast ([`crate::project::new_scene`]). `None`: pt
/// has nothing to add to this look, or the scene has chosen.
///
/// ```
/// use kiln_mcp::look::best_line;
/// let s = |t: &str| kiln_lang::parse(&format!("kiln 1\nscene s\n{t}\n")).unwrap();
/// let l = best_line(&s("render mode=fast"), "about 4 s a picture here").unwrap();
/// assert_eq!(l, "best quality: render mode=pt, about 4 s a picture here");
/// assert_eq!(best_line(&s("render mode=pt"), ""), None);
/// assert_eq!(best_line(&s("render mode=fast\nextra look \"toon\""), ""), None);
/// ```
pub fn best_line(s: &Scene, takes: &str) -> Option<String> {
    (s.render.mode == kiln_ir::Mode::Fast && fast_look(s).is_none())
        .then(|| format!("best quality: render mode=pt, {takes}"))
}

/// Why the finals of a `render mode=pt` scene go to fast all the same: pt has no ink lines, and
/// toon bands and unlit colours gain nothing from bounced light. `None` = pt draws it, also for
/// any scene that says `render look=realistic|cinematic` itself.
///
/// ```
/// use kiln_mcp::look::fast_look;
/// let s = |t: &str| kiln_lang::parse(&format!("kiln 1\nscene s\nmesh b cube\n{t}\n")).unwrap();
/// assert_eq!(fast_look(&s("mat m base=1,0,0\nobj A mesh=b mat=m")), None);
/// assert_eq!(fast_look(&s("mat m unlit=on\nobj A mesh=b mat=m")), Some("flat look"));
/// assert_eq!(fast_look(&s("extra look \"toon\"")), Some("toon look"));
/// let ink = "mat m base=0,0,0 unlit=on\nmat c base=1,0,0\nobj A mesh=b mat=c outline=0.002 ink=m";
/// assert_eq!(fast_look(&s(ink)), Some("ink lines"));
/// assert_eq!(fast_look(&s(&format!("{ink}\nextra look \"cinematic\""))), None);
/// ```
pub fn fast_look(s: &Scene) -> Option<&'static str> {
    let (look, set) = look_of(s);
    if set && matches!(look, "realistic" | "cinematic") {
        return None;
    }
    if set && look == "toon" || s.materials.iter().any(|m| m.toon.is_some()) {
        return Some("toon look");
    }
    let mut drawn = s
        .objects
        .iter()
        .filter(|o| o.visible && o.camera && matches!(o.kind, ObjKind::Mesh(_)))
        .peekable();
    if !s.lineart.is_empty()
        || s.objects
            .iter()
            .any(|o| matches!(&o.kind, ObjKind::Mesh(m) if m.outline.is_some()))
    {
        return Some("ink lines");
    }
    // unlit, or light of its own on black
    let flat = |m: &kiln_ir::Material| {
        m.unlit
            || (m.emit_strength > 0.0
                && m.emit != [0.0; 3]
                && m.base[..3].iter().all(|c| *c < 0.02))
    };
    let all = drawn.peek().is_some()
        && drawn.all(|o| {
            let m = s.obj_mats(o);
            !m.is_empty() && m.iter().all(|m| s.material(*m).is_some_and(flat))
        });
    all.then_some("flat look")
}

/// Does the native renderer draw material `rim=`? Probed once from what kiln-io exports for it,
/// so the toon preset turns rim on by itself when the renderer gains it.
pub fn rim_native() -> bool {
    static R: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *R.get_or_init(|| {
        let Ok(s) =
            kiln_lang::parse("kiln 1\nscene s\nmat m rim=0.3\nmesh b cube\nobj A mesh=b mat=m\n")
        else {
            return false;
        };
        let Ok(e) = kiln_io::export::export(&s, &mut kiln_io::glb::Assets::new(".")) else {
            return false;
        };
        let doc: serde_json::Value = kiln_io::glb::split(&e.glb)
            .ok()
            .and_then(|(j, _)| serde_json::from_slice(j).ok())
            .unwrap_or_default();
        rim_key(&doc["materials"]) || rim_key(&e.extras)
    })
}

/// A key named `rim`, `*_rim` or `rim_*` anywhere in `v` (not `primitives`).
fn rim_key(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Object(m) => m
            .iter()
            .any(|(k, v)| k == "rim" || k.ends_with("_rim") || k.starts_with("rim_") || rim_key(v)),
        serde_json::Value::Array(a) => a.iter().any(rim_key),
        _ => false,
    }
}

/// A slab or card (one side under a tenth of the largest): no outline, it would ring the floor.
fn flat(scale: [f32; 3]) -> bool {
    let (lo, hi) = scale.iter().fold((f32::MAX, 0f32), |(a, b), x| {
        (a.min(x.abs()), b.max(x.abs()))
    });
    lo < hi * 0.1
}

/// The one `look:` line of `scene open` (and of an edit that switches the look): which preset is
/// on, what it does, how to change it.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\n").unwrap();
/// assert!(kiln_mcp::look::look_hint(&s).starts_with("look: realistic preset on new things"));
/// ```
pub fn look_hint(s: &Scene) -> String {
    let (l, set) = look_of(s);
    // toon in a `mode=pt` scene: say what the finals do
    let by = match fast_look(s) {
        Some(why) if s.render.mode == kiln_ir::Mode::Pt => {
            format!("; quality: finals render fast ({why}), mode=pt on the render call forces pt")
        }
        _ => String::new(),
    };
    let how = if set { "" } else { " (default)" };
    let t = match l {
        "realistic" => format!("look: realistic preset on new things{how}: suns {SUN_K} K + {SUN_ANGLE}° soft, mats rough-noise (native), water ior 1.333, leaf cut-outs, f/{FSTOP} with focus=; `render look=realistic` applies it to the whole scene (sky {SKY_K} K, AgX); look=toon|none switches"),
        "toon" => format!("look: toon preset on new things{how}: soft ramp {TOON_RAMP} with lavender shadow, {} mm brown outline{}; `render look=toon` applies it to the whole scene (view=Standard, sat {TOON_SAT}); look=realistic|none switches", OUTLINE * 1000.0, if rim_native() { ", rim" } else { "" }),
        "cinematic" => "look: cinematic: realistic preset on new things, plus soft bloom, warm/cool grade, edge fringe, vignette, grain (comp cine_* lines: edit or `rm comp cine_grain`) and motion blur when animated; DoF needs cam focus=; look=realistic|toon|none".into(),
        _ => "look: no preset; `render look=realistic|cinematic|toon` turns one on".into(),
    };
    t + &by
}

/// Stops of the toon preset ramp: lavender shadow, a soft edge (0.45..0.55 of the ramp, here of
/// the lit range [`toon_lit`]) half way from shade to full light, white above.
pub fn toon_ramp_line(s: &Scene) -> String {
    let (lo, hi) = toon_lit(s);
    let n = |x: f32| kiln_oracle::report::num(x as f64, 3);
    let (e, d) = (lo + (hi - lo) * 0.5, (hi - lo) * 0.05);
    let sh = TOON_SHADOW.map(n).join(",");
    format!(
        "ramp {TOON_RAMP} linear 0:{sh} {}:{sh} {}:1,1,1",
        n(e - d),
        n(e + d)
    )
}

/// Statement keys present (aliases and `+=` folded).
fn keys_of(toks: &[crate::text::Tok]) -> Vec<String> {
    toks.iter()
        .skip(1)
        .filter_map(|t| {
            crate::text::kv(&t.text).map(|(k, _)| k.trim_end_matches('+').to_ascii_lowercase())
        })
        .collect()
}

fn named(n: &str, words: &[&str]) -> bool {
    let n = n.to_ascii_lowercase();
    words.iter().any(|w| n.contains(w))
}

/// Keys the preset adds to one statement that makes a new entity.
fn augment(
    st: &str,
    look: &str,
    s: &Scene,
    planes: &[String],
    need: &mut (bool, bool),
) -> Vec<String> {
    let look = if look == "cinematic" {
        "realistic"
    } else {
        look
    };
    let toks = crate::text::tokens(st);
    let Some(kw) = toks.first().map(|t| crate::text::keyword(&t.text)) else {
        return vec![];
    };
    let Some(name) = toks.get(1).filter(|t| crate::text::kv(&t.text).is_none()) else {
        return vec![];
    };
    let name = crate::text::unquote(&name.text);
    let k = keys_of(&toks);
    let has = |ks: &[&str]| k.iter().any(|x| ks.contains(&x.as_str()));
    let new_obj = !s.objects.iter().any(|o| o.name == name);
    let new_mat = !s.materials.iter().any(|m| m.name == name);
    let lit = has(&[
        "emit",
        "emission",
        "emissive",
        "unlit",
        "transmission",
        "toon",
    ]);
    let mut add = vec![];
    match (look, kw.as_str()) {
        ("realistic", "light") if new_obj => {
            let kind = toks.get(2).map(|t| t.text.to_ascii_lowercase());
            if kind.as_deref() == Some("sun") {
                if !has(&["color", "colour", "temp"]) {
                    add.push(format!("temp={SUN_K}"));
                }
                if !has(&["angle"]) {
                    add.push(format!("angle={SUN_ANGLE}"));
                }
            }
        }
        ("realistic", "mat") if new_mat => {
            if named(&name, &WATER_WORDS) {
                for (key, v) in WATER {
                    let alias: &[&str] = if key == "rough" {
                        &["rough", "roughness"]
                    } else {
                        &[key]
                    };
                    if !has(alias) {
                        add.push(format!("{key}={v}"));
                    }
                }
            } else {
                if named(&name, &LEAF_WORDS) && has(&["base_tex"]) && !has(&["alpha", "alpha_mode"])
                {
                    add.push("alpha=mask".into());
                }
                // a graph describes the surface itself
                let graph = toks.get(2).is_some_and(|t| t.text.starts_with('{') || (t.text.contains('(') && crate::text::kv(&t.text).is_none()));
                if !lit && !graph && !has(&["x", "mr_tex", "vary"]) {
                    add.push(VARY.into());
                }
            }
        }
        ("realistic", "cam")
            if new_obj
                && has(&["focus", "focus_obj", "focus_distance", "focus_object"])
                && !has(&["fstop", "f_stop", "aperture"]) =>
        {
            add.push(format!("fstop={FSTOP}"));
        }
        ("toon", "mat") if new_mat && name != TOON_INK && !lit => {
            add.push(format!("toon={TOON_RAMP}"));
            need.0 = true;
            if rim_native() && !has(&["rim"]) {
                add.push(format!("rim={RIM}"));
            }
        }
        ("toon", "obj") if new_obj && !has(&["outline"]) => {
            let mesh = toks.iter().find_map(|t| match crate::text::kv(&t.text) {
                Some(("mesh", v)) => Some(crate::text::unquote(v)),
                _ => None,
            });
            let scale = toks.iter().find_map(|t| match crate::text::kv(&t.text) {
                Some(("scale", v)) => {
                    let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    (n.len() == 3).then(|| [n[0], n[1], n[2]])
                }
                _ => None,
            });
            if mesh.is_some_and(|m| !planes.contains(&m)) && !scale.is_some_and(flat) {
                add.push(format!("outline={OUTLINE} ink={TOON_INK}"));
                need.1 = true;
            }
        }
        _ => {}
    }
    add
}

/// Lines that apply preset `look` to what the scene already has (only values still at their
/// defaults, so an agent's own choices stay).
pub fn apply_all(s: &Scene, look: &str, planes: &[String], dir: &std::path::Path) -> Vec<String> {
    let mut out = vec![];
    let n = |x: f32| kiln_oracle::report::num(x as f64, 3);
    let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    match look {
        "cinematic" => {
            out.extend(apply_all(s, "realistic", planes, dir));
            out.extend(kiln_lang::looks::cinematic(s));
        }
        "realistic" => {
            if s.render.view == "Standard" {
                out.push("render view=AgX".into());
            }
            for o in &s.objects {
                let ObjKind::Light(l) = &o.kind else { continue };
                if l.kind != LightKind::Sun {
                    continue;
                }
                let mut kv = vec![];
                if l.temp.is_none() && l.color == [1.0; 3] {
                    kv.push(format!("temp={SUN_K}"));
                }
                if (l.angle.to_degrees() - 0.526).abs() < 0.01 {
                    kv.push(format!("angle={SUN_ANGLE}"));
                }
                if !kv.is_empty() {
                    out.push(format!("light {} {}", o.name, kv.join(" ")));
                }
            }
            let w = &s.world;
            if w.hdri.is_none()
                && w.pano.is_none()
                && w.color[0] == w.color[1]
                && w.color[1] == w.color[2]
                && w.color[0] > 0.0
            {
                let k = kiln_ir::kelvin_rgb(SKY_K);
                let f = luma(w.color) / luma(k).max(1e-6);
                out.push(format!("world color={}", k.map(|c| n(c * f)).join(",")));
            }
            for m in &s.materials {
                let lit = m.unlit
                    || m.transmission > 0.5
                    || m.toon.is_some()
                    || (m.emit != [0.0; 3] && m.emit_strength > 0.0);
                let mut kv = vec![];
                if named(&m.name, &WATER_WORDS) {
                    if m.ior == 1.5 && m.transmission == 0.0 {
                        kv.extend(WATER.iter().map(|(k, v)| format!("{k}={v}")));
                    }
                } else {
                    if named(&m.name, &LEAF_WORDS)
                        && m.tex(TexSlot::Base).is_some()
                        && m.alpha == kiln_ir::AlphaMode::Opaque
                    {
                        kv.push("alpha=mask".into());
                    }
                    if !lit && m.vary == 0.0 && m.graph.is_none() && m.extras.is_empty() && m.tex(TexSlot::Mr).is_none() {
                        kv.push(VARY.into());
                    }
                }
                if !kv.is_empty() {
                    out.push(format!("mat {} {}", m.name, kv.join(" ")));
                }
            }
            // f/5.6 and sharp on what the camera shows, for cameras with no depth of field: a distance, and only when
            // something moves the thing itself
            let on = kiln_io::views::sharp_on(s, FSTOP, &mut kiln_io::glb::Assets::quick(dir));
            for (cam, o, at) in on.unwrap_or_default() {
                let free = |c: &kiln_ir::Camera| c.dof.is_none() && c.works_out().is_none() && c.blur.is_none();
                if let (Some((name, ObjKind::Camera(c))), Some(o)) =
                    (s.object(cam).map(|o| (&o.name, &o.kind)), s.object(o))
                {
                    if free(c) {
                        let at = at.map_or(format!("sharp={}", crate::text::quote(&o.name)), |v| format!("focus={}", n(v as f32)));
                        out.push(format!("cam {} fstop={FSTOP} {at}", crate::text::quote(name)));
                    }
                }
            }
        }
        "toon" => {
            if s.render.view != "Standard" {
                out.push("render view=Standard".into());
            }
            if !s.ramps.iter().any(|r| r.name == TOON_RAMP) {
                out.push(toon_ramp_line(s));
            }
            let rim = rim_native();
            for m in &s.materials {
                let lit = m.unlit
                    || m.transmission > 0.5
                    || m.toon.is_some()
                    || m.name == TOON_INK
                    || (m.emit != [0.0; 3] && m.emit_strength > 0.0);
                if !lit {
                    let r = if rim && m.rim == 0.0 {
                        format!(" rim={RIM}")
                    } else {
                        String::new()
                    };
                    out.push(format!("mat {} toon={TOON_RAMP}{r}", m.name));
                }
            }
            let mut ink = false;
            for o in &s.objects {
                let ObjKind::Mesh(mi) = &o.kind else { continue };
                if !o.visible || !o.camera || mi.outline.is_some() || flat(o.xf.scale) {
                    continue;
                }
                let mesh = s
                    .meshes
                    .iter()
                    .find(|m| m.id == mi.mesh)
                    .map(|m| m.name.clone());
                if mesh.is_some_and(|m| planes.contains(&m)) {
                    continue;
                }
                out.push(format!("obj {} outline={OUTLINE} ink={TOON_INK}", o.name));
                ink = true;
            }
            if ink && !s.materials.iter().any(|m| m.name == TOON_INK) {
                out.push(format!("mat {TOON_INK} base={INK} unlit=on"));
            }
            if s.render.comp.is_empty() {
                out.push(format!("comp looksat hsv in=render sat={TOON_SAT}"));
            }
        }
        _ => {}
    }
    out
}

/// `render look=` with a word that is no look, which would be written and do nothing.
///
/// ```
/// let e = |l: &str| kiln_mcp::look::unknown(&[(1, l.to_string())]);
/// assert!(e("render look=foo").unwrap().hint.contains("cinematic"));
/// for ok in ["cinematic", "Punchy", "high_contrast", "\"AgX - Base Contrast\"", "None"] {
///     assert!(e(&format!("render spp=8 look={ok}")).is_none(), "{ok}");
/// }
/// ```
pub fn unknown(stmts: &[(usize, String)]) -> Option<crate::out::ToolError> {
    stmts.iter().find_map(|(no, st)| {
        let toks = crate::text::tokens(st);
        if crate::text::keyword(&toks.first()?.text) != "render" {
            return None;
        }
        let v = toks.iter().find_map(|t| crate::text::kv(&t.text).filter(|k| k.0 == "look"))?.1;
        let v = crate::text::unquote(v);
        let blender = kiln_lang::num::look_name("AgX", &v);
        let known = LOOKS.iter().any(|l| l.eq_ignore_ascii_case(&v)) || blender == "None" || blender.contains(" - ");
        (!known).then(|| {
            crate::out::ToolError::new("E_PARSE", format!("no look '{v}'"), format!("{}; or of the colours alone: punchy contrast high_contrast low_contrast greyscale", LOOKS.join(" "))).at(*no, 1)
        })
    })
}

/// The look-preset pass over an edit's statements: `render look=realistic|cinematic|toon|none` is taken out,
/// stored as `extra look "<name>"` and applied to what exists ([`apply_all`], first, so the
/// edit's own lines win); every statement that makes a new mat, light, cam or obj gets the active
/// preset's keys it does not set itself. Returns the statements and the look named, if any.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\n").unwrap();
/// let st = vec![(1, "light Sun sun strength=3".to_string()), (2, "mat Pool base=0.1,0.3,0.4".to_string())];
/// let (out, set) = kiln_mcp::look::preset_stmts(&st, &s, std::path::Path::new("."));
/// assert_eq!(set, None);
/// assert_eq!(out[0].1, "light Sun sun strength=3 temp=5000 angle=2");
/// assert_eq!(out[1].1, "mat Pool base=0.1,0.3,0.4 ior=1.333 transmission=0.985 rough=0.05");
/// let st = vec![(1, "render look=toon res=640x360".to_string()), (2, "mat Skin base=1,0.5,0.4".to_string())];
/// let (out, set) = kiln_mcp::look::preset_stmts(&st, &s, std::path::Path::new("."));
/// assert_eq!(set, Some("toon"));
/// let t: Vec<&str> = out.iter().map(|x| x.1.as_str()).collect();
/// assert!(t.contains(&"extra look \"toon\"") && t.contains(&"render res=640x360"), "{t:?}");
/// assert!(t.iter().any(|l| l.starts_with("mat Skin base=1,0.5,0.4 toon=looktoon")), "{t:?}");
/// assert!(t.iter().any(|l| l.starts_with("ramp looktoon linear 0:0.44,0.398,0.493")), "{t:?}");
/// ```
pub fn preset_stmts(
    stmts: &[(usize, String)],
    s: &Scene,
    dir: &std::path::Path,
) -> (Vec<(usize, String)>, Option<&'static str>) {
    let mut body = vec![];
    let mut chosen: Option<(&'static str, usize)> = None;
    // the edit says itself how finals render
    let mut route = false;
    for (no, st) in stmts {
        let toks = crate::text::tokens(st);
        if toks
            .first()
            .map(|t| crate::text::keyword(&t.text))
            .as_deref()
            == Some("render")
        {
            let mut keep = vec![toks[0].text.clone()];
            let mut hit = None;
            for t in &toks[1..] {
                match crate::text::kv(&t.text) {
                    Some(("look", v)) => match LOOKS
                        .iter()
                        .find(|l| l.eq_ignore_ascii_case(&crate::text::unquote(v)))
                    {
                        Some(l) => hit = Some(*l),
                        None => keep.push(t.text.clone()),
                    },
                    Some(("mode" | "engine", _)) => {
                        route = true;
                        keep.push(t.text.clone());
                    }
                    _ => keep.push(t.text.clone()),
                }
            }
            if let Some(l) = hit {
                chosen = Some((l, *no));
                if keep.len() > 1 {
                    body.push((*no, keep.join(" ")));
                }
                continue;
            }
        }
        body.push((*no, st.clone()));
    }
    // plane meshes (scene + this edit) get no outline
    let mut planes: Vec<String> = s
        .meshes
        .iter()
        .filter(|m| matches!(m.src, kiln_ir::MeshSrc::Prim(kiln_ir::Prim::Plane { .. })))
        .map(|m| m.name.clone())
        .collect();
    for (_, st) in &body {
        let t = crate::text::tokens(st);
        if t.len() > 2 && crate::text::keyword(&t[0].text) == "mesh" && t[2].text == "plane" {
            planes.push(crate::text::unquote(&t[1].text));
        }
    }
    let look = chosen.map(|c| c.0).unwrap_or_else(|| look_of(s).0);
    let mut out = vec![];
    if let Some((l, no)) = chosen {
        out.push((no, format!("extra look \"{l}\"")));
        // these two are made of bounced light: pt, unless the scene or this edit chose a route
        let open = s.render.mode == kiln_ir::Mode::Blender
            && s.render.engine == kiln_ir::Engine::Eevee
            && !route;
        if open && matches!(l, "realistic" | "cinematic") {
            out.push((no, "render mode=pt".into()));
        }
        out.extend(apply_all(s, l, &planes, dir).into_iter().map(|x| (no, x)));
    }
    let mut need = (false, false);
    let first = body.first().map(|b| b.0).unwrap_or(1);
    for (no, st) in body {
        let add = augment(&st, look, s, &planes, &mut need);
        out.push((
            no,
            if add.is_empty() {
                st
            } else {
                format!("{st} {}", add.join(" "))
            },
        ));
    }
    let made = |out: &[(usize, String)], l: String| out.iter().any(|(_, x)| x.starts_with(&l));
    if need.0
        && !s.ramps.iter().any(|r| r.name == TOON_RAMP)
        && !made(&out, format!("ramp {TOON_RAMP} "))
    {
        out.push((first, toon_ramp_line(s)));
    }
    if need.1
        && !s.materials.iter().any(|m| m.name == TOON_INK)
        && !made(&out, format!("mat {TOON_INK} "))
    {
        out.push((first, format!("mat {TOON_INK} base={INK} unlit=on")));
    }
    (out, chosen.map(|c| c.0))
}

#[cfg(test)]
mod probe_tests {
    /// A baked inverted-hull outline (body slot 0, culled ink hull slot 1 around it): the
    /// camera sees the body through the hull, so the probe row is the body, not the ink.
    #[test]
    fn cinematic_fills_in_only_what_is_unset() {
        use super::{look_hint, look_of, preset_stmts, Scene};
        let text = |s: &Scene, e: &str| -> Vec<String> {
            let (out, set) = preset_stmts(&[(1, e.to_string())], s, std::path::Path::new("."));
            assert_eq!(set, Some("cinematic"));
            out.into_iter().map(|x| x.1).collect()
        };
        let head =
            "kiln 1\nscene s\nmesh c cube\nobj A mesh=c\nlight Sun sun strength=3 temp=6500\n";
        let s = kiln_lang::parse(head).unwrap();
        let t = text(&s, "render look=cinematic");
        assert!(t.contains(&"extra look \"cinematic\"".to_string()));
        assert!(
            t.contains(&"light Sun angle=2".to_string()),
            "the light's own temp stays: {t:?}"
        );
        assert_eq!(t.iter().filter(|l| l.starts_with("comp cine_")).count(), 4);
        assert!(
            !t.iter().any(|l| l.contains("shutter")),
            "nothing moves: {t:?}"
        );
        // Applied, it parses, stays on for new things and has nothing left to add.
        let new: Vec<_> = t
            .into_iter()
            .filter(|l| !l.starts_with("light Sun"))
            .collect();
        let s = kiln_lang::parse(&format!("{head}{}\n", new.join("\n"))).unwrap();
        assert_eq!(look_of(&s), ("cinematic", true));
        assert!(look_hint(&s).starts_with("look: cinematic"));
        assert!(!text(&s, "render look=cinematic").iter().any(|l| l.starts_with("comp") || l.starts_with("bloom")));
        let (out, _) = preset_stmts(&[(1, "light Low sun strength=1".into())], &s, std::path::Path::new("."));
        assert_eq!(out[0].1, "light Low sun strength=1 temp=5000 angle=2");
        // A scene's own grade is left alone.
        let s = kiln_lang::parse(&format!(
            "{head}comp mine exposure ev=0.5\nbloom strength=1\n"
        ))
        .unwrap();
        let t = text(&s, "render look=cinematic");
        assert!(
            !t.iter()
                .any(|l| l.starts_with("comp") || l.starts_with("bloom")),
            "{t:?}"
        );
    }

    #[test]
    fn outline_ink_slot_is_skipped() {
        let mut s = kiln_lang::parse(
            "kiln 1\nscene s\nmat body base=1,0,0\nmat ink base=0,0,0 cull=true unlit=true\nmesh m cube size=1\nobj Box mesh=m outline=0.04 ink=ink outline_baked=true\ncam C pos=0,-5,0 rot=90,0,0\n"
        )
        .unwrap();
        let ids: Vec<kiln_ir::Id> = ["body", "ink"]
            .iter()
            .map(|n| s.materials.iter().find(|m| m.name == *n).unwrap().id)
            .collect();
        let cube = |k: f32| {
            let mut d = kiln_io::prim::build(&kiln_ir::Prim::Cube { size: k });
            d.prims.truncate(1);
            d.prims.remove(0)
        };
        let m = &mut s.meshes[0];
        m.src = kiln_ir::MeshSrc::Inline(Box::new(kiln_ir::MeshData {
            prims: vec![cube(1.0), cube(1.1)],
        }));
        m.mats = ids.clone();
        let a = kiln_oracle::Anim::default();
        let mut c = kiln_oracle::MeshCache::new(".");
        let g = kiln_oracle::Geo::build(&s, &a, &mut c, 0);
        let cam = kiln_oracle::CamView::active(&s, &a, &a.pose(&s, 0.0), 0).unwrap();
        let p = super::probes(&s, &g, &cam);
        assert_eq!(
            p.len(),
            1,
            "{:?}",
            p.iter().map(|x| &x.0).collect::<Vec<_>>()
        );
        assert_eq!(p[0].0, "Box/body");
    }
}

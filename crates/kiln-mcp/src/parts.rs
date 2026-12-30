//! Parts (kiln-parts, `docs/PARTS.md`). `edit` takes
//! `add part=<name> k=v ... at=x,y,z rot=rx,ry,rz scale=s name=N parent=P mat.<slot>=M` (or
//! `mat=M` for every slot): the part's GLB is made once under `assets/parts/` (content-addressed)
//! and the slot materials, mesh and object join the edit's transaction. Slots without a material
//! get a default IR material `<part>_<slot>` (trees and bushes: `oak_bark`, `birch_bark`, `fir_bark`). `inspect what=parts` is the catalog, so it costs
//! tokens only when asked; `sel=<part>` there describes one part.
use crate::out::ToolError;
use kiln_ir::Scene;
use kiln_parts::{AddOpts, PartError};
use std::path::Path;

/// `key=value` pairs, in order.
pub type Kv = Vec<(String, String)>;

/// A part error as a tool error: `E_PART: <kiln-parts code>: msg; hint: h`.
///
/// ```
/// let e = kiln_parts::PartError::new("unknown_part", "no part named 'bolt'", "parts: table chair");
/// let t = kiln_mcp::parts::tool_error(e).to_string();
/// assert!(t.starts_with("E_PART: unknown_part: no part named 'bolt'; hint: parts: table chair; other things: "), "{t}");
/// ```
pub fn tool_error(e: PartError) -> ToolError {
    let more = match e.code.to_string().as_str() {
        "unknown_part" => "; other things: your own shape in a `code` block, or a CC0 model (inspect what=assets sel=<words>)",
        _ => "",
    };
    // kiln-parts hints speak CLI flags; say it in edit words
    let hint = e
        .hint
        .replace("--name", "name=")
        .replace("--mat", "mat.<slot>=")
        .replace("--at", "at=");
    ToolError::new("E_PART", format!("{}: {}", e.code, e.msg), hint + more)
}

/// The parts a search word names, as lines that add them; `None` when there is none.
///
/// ```
/// let t = kiln_mcp::parts::named("coffee mug").unwrap();
/// assert!(t.contains("add part=mug name=Mug at=x,y,z"), "{t}");
/// assert!(kiln_mcp::parts::named("oak bark").is_none());
/// ```
pub fn named(q: &str) -> Option<String> {
    if q.split_whitespace().any(|w| crate::people::means(&w.to_lowercase())) {
        return Some("Kiln makes people itself (what=parts sel=person): add part=person name=Mia body=woman age=31 at=x,y,z".into());
    }
    let v: Vec<String> = q
        .split_whitespace()
        .filter_map(|w| kiln_parts::find(&w.to_lowercase()).ok())
        .map(|d| {
            let up = d.name[..1].to_uppercase() + &d.name[1..];
            format!("add part={} name={up} at=x,y,z", d.name)
        })
        .collect();
    (!v.is_empty()).then(|| {
        let v = v.join("; ");
        format!("Kiln has a simple one built in (what=parts): {v}")
    })
}

/// The `key=value` words of an `add` statement (after the keyword), unquoted; `as=` is `name=`. Any other word is
/// an error at line `no`.
///
/// ```
/// let t = kiln_mcp::text::tokens(r#"add part=bottle h=0.3 name="Big bottle" at=0,0,1"#);
/// let kv = kiln_mcp::parts::words(&t[1..], 1).unwrap();
/// assert_eq!(kv[2], ("name".to_string(), "Big bottle".to_string()));
/// assert!(kiln_mcp::parts::words(&kiln_mcp::text::tokens("add bottle")[1..], 1).is_err());
/// ```
pub fn words(toks: &[crate::text::Tok], no: usize) -> Result<Vec<(String, String)>, ToolError> {
    toks.iter()
        .map(|t| match crate::text::kv(&t.text) {
            Some(("as", v)) => Ok(("name".to_string(), crate::text::unquote(v))),
            Some((k, v)) => Ok((k.to_string(), crate::text::unquote(v))),
            None => Err(ToolError::new(
                "E_EDIT",
                format!("'{}' in add", t.text),
                match kiln_parts::find(&t.text) {
                    Ok(_) => format!("add part={} at=x,y,z", t.text),
                    Err(_) => "add part=<name> k=v ... at=x,y,z".into(),
                },
            )
            .at(no, t.col)),
        })
        .collect()
}

fn vec3(k: &str, v: &str, one: bool) -> Result<[f32; 3], ToolError> {
    let n: Vec<f32> = v
        .split(',')
        .map(|x| x.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| ToolError::new("E_EDIT", format!("bad {k}={v}"), format!("{k}=x,y,z")))?;
    match n.as_slice() {
        [x, y, z] => Ok([*x, *y, *z]),
        [s] if one => Ok([*s; 3]),
        _ => Err(ToolError::new(
            "E_EDIT",
            format!("bad {k}={v}"),
            format!("{k}=x,y,z"),
        )),
    }
}

/// An `add` statement split into the part name, its params and the placement.
///
/// ```
/// let kv: Vec<(String, String)> = [("part", "table"), ("w", "1.4"), ("at", "1,0,0"), ("rot", "0,0,90"), ("mat.top", "oak")]
///     .iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
/// let (part, params, o) = kiln_mcp::parts::split(&kv).unwrap();
/// assert_eq!((part.as_str(), params.len(), o.pos, o.rot_deg[2]), ("table", 1, [1.0, 0.0, 0.0], 90.0));
/// assert_eq!(o.mats, vec![("top".to_string(), "oak".to_string())]);
/// ```
pub fn split(kv: &[(String, String)]) -> Result<(String, Kv, AddOpts), ToolError> {
    let mut part = None;
    let mut params = vec![];
    let mut o = AddOpts::default();
    let mut all_mat = None;
    for (k, v) in kv {
        match k.as_str() {
            "part" => part = Some(v.clone()),
            "at" | "pos" => o.pos = vec3(k, v, false)?,
            "rot" => o.rot_deg = vec3(k, v, false)?,
            "scale" => o.scale = vec3(k, v, true)?,
            "name" => o.name = Some(v.clone()),
            "parent" => o.parent = Some(v.clone()),
            "mat" => all_mat = Some(v.clone()),
            _ => match k.strip_prefix("mat.") {
                Some(slot) => o.mats.push((slot.to_string(), v.clone())),
                None => params.push((k.clone(), v.clone())),
            },
        }
    }
    let part = part.ok_or_else(|| {
        ToolError::new(
            "E_EDIT",
            "add needs part=<name>",
            "inspect what=parts lists the catalog",
        )
    })?;
    if part == "person" {
        o.mats.extend(all_mat.map(|m| ("".into(), m)));
        return Ok((part, params, o));
    }
    // `mat.0` / `mat.default` (agent test v3 product: two E_PART): a slot index, or the only slot
    if !o.mats.is_empty() {
        let def = kiln_parts::find(&part).map_err(tool_error)?;
        for (slot, _) in o.mats.iter_mut() {
            if def.slots.iter().any(|s| s.name == slot) {
                continue;
            }
            let only = (def.slots.len() == 1
                && matches!(slot.as_str(), "default" | "all" | "*" | "main" | "surface"))
            .then(|| &def.slots[0]);
            if let Some(s) = slot
                .parse::<usize>()
                .ok()
                .and_then(|i| def.slots.get(i))
                .or(only)
            {
                *slot = s.name.to_string();
            }
        }
    }
    if let Some(m) = all_mat {
        let def = kiln_parts::find(&part).map_err(tool_error)?;
        for s in def.slots {
            if !o.mats.iter().any(|(n, _)| n == s.name) {
                o.mats.push((s.name.to_string(), m.clone()));
            }
        }
    }
    Ok((part, params, o))
}

/// Add one part to `scene` (GLB under `dir/assets/parts/`); returns the object name.
pub fn add(scene: &mut Scene, dir: &Path, kv: &[(String, String)]) -> Result<String, ToolError> {
    let (part, params, o) = split(kv)?;
    if part == "person" {
        return crate::people::add(scene, dir, &params, &o);
    }
    // `cover=Ground`: many of it, over that surface
    if params.iter().any(|(k, _)| k == "cover") {
        return kiln_parts::cover(scene, dir, &part, &params, &o).map_err(tool_error);
    }
    kiln_parts::add_part(scene, dir, &part, &params, &o)
        .map(|a| a.name)
        .map_err(tool_error)
}

/// One line per part: description, slots, `key=default` params.
///
/// ```
/// let t = kiln_mcp::parts::lookup("table,chair,sofa,shelf");
/// assert_eq!(t.lines().count(), 5, "{t}");
/// assert!(t.starts_with("table: ") && t.contains(" | slots: top legs | "), "{t}");
/// let s = kiln_mcp::parts::lookup("sofa,table,cube,mug");
/// assert!(s.starts_with("sofa: ") && s.lines().next().unwrap().ends_with("open shells, not for booleans"), "{s}");
/// assert!(!s.lines().nth(1).unwrap().contains("open shells"), "{s}");
/// ```
fn compact(q: &str) -> String {
    if q == "person" {
        return crate::people::LINE.into();
    }
    if kiln_parts::rigs::find_rig(q).is_some() {
        return format!("{q}: rig (sel={q} for landmarks and bones)");
    }
    match kiln_parts::find(q) {
        Err(e) => tool_error(e).to_string(),
        Ok(d) => {
            let slots: Vec<&str> = d.slots.iter().map(|s| s.name).collect();
            let ps: Vec<String> = d
                .params
                .iter()
                .map(|p| {
                    let l = kiln_parts::params::describe_line(p);
                    let mut it = l.splitn(2, " = ");
                    let k = it.next().unwrap_or("").trim().to_string();
                    let v = it
                        .next()
                        .unwrap_or("")
                        .split("  ")
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    format!("{k}={v}")
                })
                .collect();
            let open = if d.solid {
                ""
            } else {
                " | open shells, not for booleans"
            };
            format!(
                "{}: {} | slots: {} | {}{open}",
                d.name,
                d.desc,
                slots.join(" "),
                ps.join(" ")
            )
        }
    }
}

/// `inspect what=parts`: the catalog (`q` empty), or one part's slots and params.
///
/// ```
/// assert!(kiln_mcp::parts::lookup("").contains("\ntable: "));
/// let t = kiln_mcp::parts::lookup("table");
/// assert!(t.starts_with("table: ") && t.contains("\nslots: top legs"));
/// assert!(kiln_mcp::parts::lookup("nope").starts_with("E_PART: unknown_part"));
/// ```
///
/// `sel=a,b,c` describes each (P2 room r1/r2 asked one part per call, 5-6 calls each):
///
/// ```
/// let t = kiln_mcp::parts::lookup("table, shelf");
/// assert!(t.starts_with("table: ") && t.contains("\nshelf: "), "{t}");
/// ```
pub fn lookup(q: &str) -> String {
    let q = q.trim();
    if q.is_empty() {
        return kiln_parts::list_text()
            .replace(" (describe <name>)", " (inspect what=parts sel=<name>,<name>)")
            + crate::people::LINE
            + "\nadd: edit `add part=<name> k=v at=x,y,z rot=rx,ry,rz name=N mat.<slot>=M`; \
               on=Obj drops it onto Obj's surface under at=x,y (z given: the first surface below z, \
               e.g. a shelf board); many parts in one edit, one per line; cover=Ground spreads many over a surface\n\
               photoreal: scanned CC0 models, PBR textures and skies instead of these simple shapes: inspect what=assets sel=sofa,armchair,plant,rug\n\
               room light in one line: `add lights=interior window=<Obj>` (sun through the window, window fill, warm lamp lights; sun= fill= lamp= scale them)";
    }
    if q.contains(',') {
        let names: Vec<&str> = q
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .collect();
        // rm6 asked 14 parts in one call, the full text was clipped and it asked twice more:
        // more than 3 names get one compact line each (sel=<one name> has ranges and docs)
        if names.len() > 3 {
            let mut v: Vec<String> = names.iter().map(|n| compact(n)).collect();
            v.push("(k=default; sel=<one part> for ranges and meanings; metres, Z-up, front -Y, origin bottom centre)".into());
            return v.join("\n");
        }
        return names.into_iter().map(lookup).collect::<Vec<_>>().join("\n");
    }
    if q == "person" {
        return crate::people::describe();
    }
    if let Some(t) = kiln_parts::rigs::find_rig(q) {
        let lm: Vec<&str> = t.landmarks.iter().map(|l| l.0).collect();
        let bones: Vec<&str> = t.bones.iter().map(|b| b.name).collect();
        let mut s = format!(
            "{}: {}\nlandmarks (empties <Rig>.<name>, rig space): {}\nbones: {}",
            t.name,
            t.desc,
            lm.join(" "),
            bones.join(" ")
        );
        for o in t.switches() {
            s += &format!("\nparams: {o}=on|off (default off)");
        }
        if let Some(f) = t.full {
            let more = f.bones.iter().map(|b| b.name).filter(|n| !bones.contains(n)).collect::<Vec<_>>();
            s += &format!("; full adds {}", more.join(" "));
        }
        return s + "\nflow: `add part=NAME name=Rig`; move landmarks onto the mesh (`obj Rig.knee_L pos=..`); `fit Rig`; `bind Body [Arm..] rig=Rig`; `key Rig.<bone> frame=N rot=..`";
    }
    match kiln_parts::find(q) {
        Err(e) => tool_error(e).to_string(),
        Ok(d) => {
            let slots: Vec<&str> = d.slots.iter().map(|s| s.name).collect();
            let mut t = format!(
                "{}: {} (metres, Z-up, front -Y, origin bottom centre)\nslots: {} (default mats {}_<slot>{})",
                d.name,
                d.desc,
                slots.join(" "),
                d.name,
                match d.name {
                    "tree" => ", leaf oak_leaf birch_leaf fir_needles (oak and birch at mid, far: tree_leaf), bark <kind>_bark",
                    "bush" => ", leaf birch_leaf (mid, far: bush_leaf), bark oak_bark",
                    "trunk" => ", bark <kind>_bark",
                    _ => "",
                }
            );
            if !d.solid {
                t += "\nopen overlapping shells (not watertight): fine to render, not for booleans or volume (mesh extras solid=false)";
            }
            for p in d.params {
                t += "\n";
                t += &kiln_parts::params::describe_line(p);
            }
            t
        }
    }
}

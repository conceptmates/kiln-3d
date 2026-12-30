//! The nearest names that exist, for one that does not: three, nearest first.
use crate::out::ToolError;
use crate::project::lev;
use std::path::Path;

/// Before the other names, when one is meant most likely.
pub const ALSO: &str = "; also near: ";

/// How many a reply names.
const MANY: usize = 3;

/// The words of a name: `Table_Leg2`, `tableLeg` and `table-leg` have `table` and `leg`.
fn words(n: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut low = false;
    for c in n.chars() {
        if !c.is_alphabetic() || c.is_uppercase() && low {
            out.push(String::new());
        }
        low = c.is_lowercase();
        if c.is_alphabetic() {
            let at = out.len() - 1;
            out[at].extend(c.to_lowercase());
        }
    }
    out.retain(|w| w.len() > 1);
    out
}

/// The up to three of `of` that are nearest to `got`: the same letters, the same word in it, or few letters apart. `of`:
/// names, each with what it is about (empty: the name says it).
///
/// ```
/// let of = |v: &[&str]| v.iter().map(|n| (n.to_string(), String::new())).collect::<Vec<_>>();
/// let v = of(&["TableTop", "TableLeg1", "TableLeg2", "Lamp", "Floor"]);
/// assert_eq!(kiln_mcp::near::three("tabletop", &v)[0], "TableTop");
/// assert_eq!(kiln_mcp::near::three("Table", &v), ["TableTop", "TableLeg1", "TableLeg2"]);
/// assert_eq!(kiln_mcp::near::three("Lmap", &v)[0], "Lamp");
/// ```
pub fn three(got: &str, of: &[(String, String)]) -> Vec<String> {
    let g = got.to_lowercase();
    let gw = words(got);
    let mut v: Vec<(usize, usize, &str)> = of
        .iter()
        .enumerate()
        .map(|(i, (n, about))| {
            let l = n.to_lowercase();
            let far = 10 * lev(&g, &l) / g.chars().count().max(l.chars().count()).max(1);
            let nw = words(n);
            let part = g.len() > 2 && l.contains(&g) || l.len() > 2 && g.contains(&l);
            let told = gw.iter().any(|w| w.len() > 2 && words(about).contains(w));
            let score = match () {
                _ if l == g => 0,
                _ if part || gw.iter().any(|w| nw.contains(w)) => 2.min(far),
                _ if told => 3.min(far),
                _ => far,
            };
            (score, i, n.as_str())
        })
        .collect();
    v.sort();
    v.into_iter().take(MANY).map(|x| x.2.to_string()).collect()
}

/// The files of the scene folder nearest to `got`, of its kind first: `nearest: a.png, b.png`, or that there is none.
pub fn files(dir: &Path, got: &str) -> String {
    /// Files looked at.
    const MOST: usize = 2000;
    const KINDS: &[&[&str]] = &[
        &["png", "jpg", "jpeg", "webp", "exr", "hdr", "tif", "tiff"],
        &["glb", "gltf", "fbx", "obj", "bvh", "blend", "usd", "ply", "stl"],
        &["wav", "mp3", "flac", "ogg", "m4a"],
        &["mp4", "mov", "mkv", "webm"],
    ];
    let ext = |f: &str| f.rsplit_once('.').map(|x| x.1.to_lowercase()).unwrap_or_default();
    let of = ext(got);
    let kind = KINDS.iter().find(|k| k.contains(&of.as_str()));
    let (mut all, mut todo, mut seen) = (vec![], vec![(dir.to_path_buf(), 0)], 0);
    while let Some((d, deep)) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            seen += 1;
            let name = e.file_name().to_string_lossy().into_owned();
            if seen > MOST || name.starts_with('.') {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() && deep < 3 => todo.push((e.path(), deep + 1)),
                Ok(t) if t.is_file() && kind.map_or(ext(&name) == of, |k| k.contains(&ext(&name).as_str())) => {
                    let p = e.path();
                    let p = p.strip_prefix(dir).unwrap_or(&p).to_string_lossy().replace('\\', "/");
                    // the name counts, not the folder
                    all.push((name, p));
                }
                _ => {}
            }
        }
    }
    all.sort();
    let got = got.rsplit('/').next().unwrap_or(got);
    let names: Vec<(String, String)> = all.iter().map(|f| (f.0.clone(), String::new())).collect();
    let mut near: Vec<&str> = vec![];
    for n in three(got, &names) {
        near.extend(all.iter().filter(|f| f.0 == n).map(|f| f.1.as_str()).find(|p| !near.contains(p)));
    }
    match near.is_empty() {
        true => "there is none of its kind beside the scene".into(),
        false => format!("nearest: {}", near.join(", ")),
    }
}

/// Where the system's words for "this file is not there" begin in an error. Windows says them in the language of the
/// computer, so its number counts and not the words; 3 is a folder on the way that is missing.
///
/// ```
/// use kiln_mcp::near::not_there;
/// assert_eq!(not_there("E_FILE: a.png: No such file or directory (os error 2)"), Some(13));
/// assert_eq!(not_there("E_FILE: a.png: The system cannot find the file specified. (os error 2)"), Some(13));
/// assert_eq!(not_there("E_FILE: a.png: Permission denied (os error 13)"), None);
/// ```
pub fn not_there(msg: &str) -> Option<usize> {
    let gone: &[&str] = if cfg!(windows) { &["(os error 2)", "(os error 3)"] } else { &["(os error 2)"] };
    msg.find(": No such file").or_else(|| msg[..gone.iter().filter_map(|g| msg.find(g)).min()?].rfind(": "))
}

/// Put the nearest files into an error about one that is not there.
pub fn file(e: &mut ToolError, dir: &Path) {
    let Some(i) = not_there(&e.msg) else {
        return;
    };
    let path = e.msg[..i].rsplit(": ").next().unwrap_or("").to_string();
    let own = dir.to_string_lossy().into_owned();
    let short = path.strip_prefix(&own).map_or(path.as_str(), |p| p.trim_start_matches(std::path::is_separator)).to_string();
    e.msg = format!("{}no file {short}", &e.msg[..i - path.len()]);
    e.hint = format!("{}; {}", files(dir, &short), e.hint);
}

/// What lines name that is not there and no renderer can use: a picture file, the target of a constraint.
pub fn missing(st: &[crate::text::Stmt], dir: &Path, things: &[(String, String)]) -> Vec<String> {
    let mut out = vec![];
    for (_, l) in st {
        let t = crate::text::tokens(l);
        let kw = t.first().map(|t| crate::text::keyword(&t.text)).unwrap_or_default();
        let n = t.get(1).map(|t| crate::text::unquote(&t.text)).unwrap_or_default();
        for (k, v) in t.iter().skip(1).filter_map(|t| crate::text::kv(&t.text)) {
            let v = crate::text::unquote(v);
            let file = match kw.as_str() {
                "mat" => k.ends_with("_tex"),
                "world" => k == "hdri",
                "obj" => matches!(k, "disp" | "displacement" | "displace"),
                "shot" => k == "scene",
                _ => false,
            };
            if file {
                let f = v.split('#').next().unwrap_or("");
                // `polyhaven:oak`, a picture made by a `tex` line
                let said = f.contains('.') || kw == "world" && !matches!(f, "" | "none" | "off");
                if said && !f.contains(':') && !dir.join(f).exists() {
                    let who = if kw == "world" { kw.clone() } else { format!("{kw} {n}") };
                    out.push(format!("! {who}: no file {f}; {}", files(dir, f)));
                }
            }
            if matches!(kw.as_str(), "con" | "ik") && matches!(k, "target" | "pole") {
                let there = |w: &str| things.iter().any(|x| x.0 == w);
                if !there(&v) && !v.split(['.', ':', '/']).next().is_some_and(there) {
                    out.push(format!("! {kw} {n}: no object '{v}'; nearest: {}", three(&v, things).join(", ")));
                }
            }
        }
    }
    out
}

/// Things without a shape that an edit made and that are called almost like one there was: `obj TabelTop pos=..` moves
/// nothing. Numbers do not count: `Row1` beside `Row2` is meant. Of lamps those that differ only in case.
///
/// ```
/// let was = [("TableTop".to_string(), String::new()), ("Row1".into(), String::new())];
/// let st = [(1, "obj TabelTop pos=0,0,1".to_string()), (2, "obj Row2 pos=0,0,1".into())];
/// assert_eq!(kiln_mcp::near::slips(&st, &was), ["! TabelTop is new and empty; if TableTop was meant: undo"]);
/// let st = [(1, "light sun sun strength=5".to_string())];
/// assert_eq!(kiln_mcp::near::slips(&st, &[("Sun".into(), String::new())]), ["! sun is one more lamp; if Sun was meant: undo"]);
/// ```
pub fn slips(st: &[crate::text::Stmt], was: &[(String, String)]) -> Vec<String> {
    let bare = |n: &str| n.chars().filter(|c| !c.is_ascii_digit()).collect::<String>();
    let mut out = vec![];
    for (_, l) in st {
        let t = crate::text::tokens(l);
        if t.len() < 2 {
            continue;
        }
        let kw = crate::text::keyword(&t[0].text);
        if kw == "light" {
            let n = crate::text::unquote(&t[1].text);
            let other = was.iter().find(|w| w.0 != n && w.0.to_lowercase() == n.to_lowercase());
            out.extend(other.filter(|_| !was.iter().any(|w| w.0 == n)).map(|w| format!("! {n} is one more lamp; if {} was meant: undo", w.0)));
        }
        if kw != "obj" {
            continue;
        }
        if t.iter().filter_map(|t| crate::text::kv(&t.text)).any(|k| matches!(k.0, "mesh" | "skin" | "name")) {
            continue;
        }
        let n = crate::text::unquote(&t[1].text);
        let like = |w: &&(String, String)| bare(&w.0) != bare(&n) && crate::words::close(&n, &w.0);
        if !was.iter().any(|w| w.0 == n) {
            if let Some(w) = was.iter().find(like) {
                out.push(format!("! {n} is new and empty; if {} was meant: undo", w.0));
            }
        }
    }
    out
}

/// Put the nearest names into an error about a name that is not there. `names`: those of a kind (`mesh`, `mat`, `obj`,
/// `part`, `preset`).
///
/// A name that is taken is answered with the ways on: change the thing, or put another in its place. The second one takes a
/// thing away that is there, so it is said in words, not as a line to send.
///
/// ```
/// let mut e = kiln_mcp::out::ToolError::new("E_EDIT", "object 'Mug' already exists", "pick another name=, or omit it");
/// kiln_mcp::near::name(&mut e, &|_| vec![]);
/// assert_eq!(e.hint, "change it: `obj Mug pos=..`; in its place: rm Mug first; one more: another name=");
/// ```
pub fn name(e: &mut ToolError, names: &dyn Fn(&str) -> Vec<(String, String)>) {
    if let Some(n) = e.msg.strip_suffix("' already exists").and_then(|m| m.split("object '").nth(1)) {
        let n = crate::text::quote(n);
        e.hint = format!("change it: `obj {n} pos=..`; in its place: rm {n} first; one more: another name=");
        return;
    }
    const SAYS: &[(&str, &str)] = &[
        ("unknown mesh '", "mesh"),
        ("unknown mat '", "mat"),
        ("unknown obj '", "obj"),
        ("no material '", "mat"),
        ("no object '", "obj"),
        ("nothing named '", "obj"),
        ("no part named '", "part"),
        ("no preset '", "preset"),
    ];
    // `aim=Lmap: no object or x,y,z by that name`
    let aim = e.msg.split_once(": no object").and_then(|(l, _)| Some((l.split_once('=')?.1.to_string(), "obj")));
    let Some((got, kind)) = aim.or(SAYS.iter().find_map(|(s, k)| Some((e.msg.split(s).nth(1)?.split('\'').next()?.to_string(), *k)))) else {
        return;
    };
    let mut all = names(kind);
    // the line itself gives the name, too
    all.retain(|n| n.0 != got);
    // a shape in the place of a mesh has its own answer
    if all.is_empty() || e.hint.contains("line of its own") || e.hint.contains("makes '") {
        return;
    }
    let near = three(&got, &all);
    let few = all.len() <= MANY;
    let list = match kind {
        "part" => "inspect what=parts",
        "preset" => "",
        "mesh" => "inspect what=mesh",
        "mat" => "inspect what=mat",
        _ => "inspect what=bbox",
    };
    let more = match (few, list) {
        (true, _) | (_, "") => String::new(),
        _ => format!(" ({} in all: {list})", all.len()),
    };
    let head = if few { "there are" } else { "nearest" };
    // what the hint says besides the names stays
    let rest = match kind {
        "part" => "; or your own shape in a `code` block, or a CC0 model (inspect what=assets sel=<words>)",
        "mat" => "; or make it first: `mat NAME base=0.6,0.6,0.6 rough=0.5`",
        "mesh" => "; or make it first: `mesh NAME cube size=1`",
        _ => "",
    };
    let every: Vec<&str> = all.iter().map(|n| n.0.as_str()).filter(|_| kind == "preset").collect();
    let rest = match every.is_empty() {
        true => rest.to_string(),
        false => format!("; all: {}", every.join("|")),
    };
    // `rm Sum` beside Sun
    let slip = e.msg.contains("nothing named '") && got.len() > 2 && crate::project::lev(&got, &near[0]) == 1;
    e.hint = match slip || crate::words::close(&got, &near[0]) {
        true if near.len() > 1 => format!("did you mean '{}'?{ALSO}{}{more}", near[0], near[1..].join(", ")),
        true => format!("did you mean '{}'?", near[0]),
        false => format!("{head}: {}{more}{}", near.join(", "), rest.replace("NAME", &crate::text::quote(&got))),
    };
}

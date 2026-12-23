//! Compact recipes: one `.kiln` line that expands to a whole graph, and back.
//!
//! - `scatter on=Ground inst=Pine density=4 seed=3 scale=0.8..1.2 rot_z=rand [align=normal]`
//! - `array inst=Post count=10 step=1,0,0 [start=x,y,z] [scale=.. rot_z=.. seed=]`
//! - `grid inst=Tile nx=5 ny=5 size=10,10 [scale=.. rot_z=.. seed=]`
//! - `tube path=circle r=2 res=64 thick=0.1 sides=8` or `tube path=line from=x,y,z to=x,y,z ...`
//!
//! [`compact`] recognises a graph only when expanding the recovered arguments gives the same
//! graph back, so printing never changes meaning.
use kiln_ir::{GeoArg, GeoGraph, GeoNode};
use std::f64::consts::TAU;

/// Recipe names.
pub const RECIPES: &[&str] = &["scatter", "array", "grid", "tube", "place", "terrain", "curve", "lathe", "loft", "text", "svg"];

const fn first<const N: usize>(all: &[(&'static str, &str)]) -> [&'static str; N] {
    let mut o = [""; N];
    let mut i = 0;
    while i < N {
        o[i] = all[i].0;
        i += 1;
    }
    o
}
const PLACE: &[&str] = &first::<{ crate::place::KEYS.len() }>(crate::place::KEYS);
const TERRAIN: &[&str] = &first::<{ crate::terrain::KEYS.len() }>(crate::terrain::KEYS);

/// Recipes that are one node of kiln's own.
fn own(recipe: &str) -> bool {
    matches!(recipe, "place" | "terrain")
}

/// Keys each recipe takes (printing order).
pub fn keys(recipe: &str) -> &'static [&'static str] {
    match recipe {
        "scatter" => &["on", "inst", "density", "seed", "scale", "rot_z", "align"],
        "place" => PLACE,
        "terrain" => TERRAIN,
        "array" => &["inst", "count", "step", "start", "seed", "scale", "rot_z"],
        "grid" => &["inst", "nx", "ny", "size", "seed", "scale", "rot_z"],
        "tube" => &["path", "r", "res", "from", "to", "thick", "sides", "caps"],
        r => crate::curves::keys(r),
    }
}

/// Default value text of a key (omitted when printing).
fn default(recipe: &str, key: &str) -> Option<&'static str> {
    Some(match (recipe, key) {
        ("scatter", "density") => "10",
        (_, "seed") => "0",
        ("scatter", "align") => "z",
        ("array", "count") => "10",
        ("array", "step") => "1,0,0",
        ("array", "start") => "0,0,0",
        ("grid", "nx") | ("grid", "ny") => "3",
        ("grid", "size") => "1,1",
        ("tube", "path") => "line",
        ("tube", "r") => "1",
        ("tube", "res") => "32",
        ("tube", "from") => "0,0,0",
        ("tube", "to") => "0,0,1",
        ("tube", "thick") => "0.1",
        ("tube", "sides") => "8",
        ("tube", "caps") => "0",
        _ => return None,
    })
}

fn nums(s: &str) -> Option<Vec<f64>> {
    s.split(',').map(|x| x.trim().parse::<f64>().ok()).collect()
}

/// Number text (6 decimals, trimmed).
pub fn fnum(v: f64) -> String {
    let r = (v * 1e6).round() / 1e6;
    let r = if r == 0.0 { 0.0 } else { r };
    format!("{r}")
}

fn node(name: &str, kind: &str, args: Vec<(&str, GeoArg)>) -> GeoNode {
    GeoNode {
        name: name.into(),
        kind: kind.into(),
        args: args.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
    }
}
fn num(v: f64) -> GeoArg {
    GeoArg::Num(vec![v])
}
fn vec3(v: &[f64]) -> GeoArg {
    GeoArg::Num(v.to_vec())
}
fn text(s: &str) -> GeoArg {
    GeoArg::Text(s.into())
}
fn link(n: &str, s: &str) -> GeoArg {
    GeoArg::Link {
        node: n.into(),
        socket: s.into(),
    }
}

/// Expand `recipe` with `args` (key, value text) into a graph.
///
/// ```
/// let g = kiln_geo::recipe::expand("scatter", &[("on".into(), "Ground".into()), ("inst".into(), "Pine".into()), ("density".into(), "4".into())]).unwrap();
/// assert_eq!(g.out, "out");
/// assert_eq!(kiln_geo::recipe::compact(&g).unwrap().0, "scatter");
/// ```
pub fn expand(recipe: &str, args: &[(String, String)]) -> Result<GeoGraph, String> {
    let ks = keys(recipe);
    if ks.is_empty() {
        return Err(format!("unknown recipe '{recipe}' ({})", RECIPES.join(" ")));
    }
    for (k, _) in args {
        if !ks.contains(&k.as_str()) {
            return Err(format!("no {k}= in {recipe}; {recipe} takes {}", ks.join(" ")));
        }
    }
    if crate::curves::is(recipe) {
        let n = kiln_curves::node(recipe, args);
        kiln_curves::check(&n)?;
        return Ok(GeoGraph {
            out: n.name.clone(),
            nodes: vec![n],
        });
    }
    if own(recipe) {
        let args = ks.iter().filter_map(|k| args.iter().find(|a| a.0 == *k));
        let arg = |v: &str| match nums(v) {
            Some(n) => GeoArg::Num(n),
            None => text(v),
        };
        let n = GeoNode {
            name: "out".into(),
            kind: recipe.into(),
            args: args.map(|(k, v)| (k.clone(), arg(v))).collect(),
        };
        if recipe == "place" {
            crate::place::Setup::new(&n)?;
        } else {
            crate::terrain::Setup::new(&n)?;
        }
        return Ok(GeoGraph {
            nodes: vec![n],
            out: "out".into(),
        });
    }
    let get = |k: &str| -> Option<String> {
        args.iter()
            .find(|(a, _)| a == k)
            .map(|(_, v)| v.clone())
            .or_else(|| default(recipe, k).map(String::from))
    };
    let f = |k: &str| -> Result<Option<f64>, String> {
        match get(k) {
            None => Ok(None),
            Some(v) => v
                .parse::<f64>()
                .map(Some)
                .map_err(|_| format!("{k}={v}: a number")),
        }
    };
    let v = |k: &str, n: usize| -> Result<Option<Vec<f64>>, String> {
        match get(k) {
            None => Ok(None),
            Some(t) => match nums(&t) {
                Some(x) if x.len() == n => Ok(Some(x)),
                _ => Err(format!("{k}={t}: {n} numbers")),
            },
        }
    };
    let mut nodes: Vec<GeoNode> = vec![];
    // the points
    let seed = f("seed")?.unwrap_or(0.0);
    let pts = match recipe {
        "scatter" => {
            match get("on") {
                Some(on) => nodes.push(node(
                    "src",
                    "object",
                    vec![("obj", text(&on)), ("space", text("relative"))],
                )),
                None => nodes.push(node("src", "input", vec![])),
            }
            nodes.push(node(
                "pts",
                "scatter",
                vec![
                    ("mesh", link("src", "")),
                    ("density", num(f("density")?.unwrap_or(10.0))),
                    ("seed", num(seed)),
                ],
            ));
            "pts"
        }
        "array" => {
            nodes.push(node(
                "pts",
                "line",
                vec![
                    ("count", num(f("count")?.unwrap_or(10.0))),
                    ("start", vec3(&v("start", 3)?.unwrap_or(vec![0.0; 3]))),
                    (
                        "offset",
                        vec3(&v("step", 3)?.unwrap_or(vec![1.0, 0.0, 0.0])),
                    ),
                ],
            ));
            "pts"
        }
        "grid" => {
            let size = v("size", 2)?.unwrap_or(vec![1.0, 1.0]);
            nodes.push(node(
                "pts",
                "grid",
                vec![
                    ("size_x", num(size[0])),
                    ("size_y", num(size[1])),
                    ("vx", num(f("nx")?.unwrap_or(3.0))),
                    ("vy", num(f("ny")?.unwrap_or(3.0))),
                ],
            ));
            "pts"
        }
        "tube" => {
            let path = get("path").unwrap_or_default();
            match path.as_str() {
                "circle" => nodes.push(node(
                    "path",
                    "curve_circle",
                    vec![
                        ("res", num(f("res")?.unwrap_or(32.0))),
                        ("r", num(f("r")?.unwrap_or(1.0))),
                    ],
                )),
                "line" => nodes.push(node(
                    "path",
                    "curve_line",
                    vec![
                        ("start", vec3(&v("from", 3)?.unwrap_or(vec![0.0; 3]))),
                        ("end", vec3(&v("to", 3)?.unwrap_or(vec![0.0, 0.0, 1.0]))),
                    ],
                )),
                p => return Err(format!("path={p}: circle|line")),
            }
            nodes.push(node(
                "prof",
                "curve_circle",
                vec![
                    ("res", num(f("sides")?.unwrap_or(8.0))),
                    ("r", num(f("thick")?.unwrap_or(0.1))),
                ],
            ));
            nodes.push(node(
                "out",
                "curve_to_mesh",
                vec![
                    ("curve", link("path", "")),
                    ("profile", link("prof", "")),
                    ("caps", num(f("caps")?.unwrap_or(0.0))),
                ],
            ));
            return Ok(GeoGraph {
                nodes,
                out: "out".into(),
            });
        }
        _ => unreachable!(),
    };
    let Some(inst) = get("inst") else {
        return Err(format!("{recipe} needs inst=<object>"));
    };
    nodes.push(node("obj", "object", vec![("obj", text(&inst))]));
    let mut iargs = vec![("points", link(pts, "")), ("inst", link("obj", ""))];
    if let Some(sc) = get("scale") {
        if let Some((a, b)) = sc.split_once("..") {
            let (a, b) = (
                a.parse::<f64>().map_err(|_| format!("scale={sc}: a..b"))?,
                b.parse::<f64>().map_err(|_| format!("scale={sc}: a..b"))?,
            );
            nodes.push(node(
                "rs",
                "random",
                vec![("min", num(a)), ("max", num(b)), ("seed", num(seed + 1.0))],
            ));
            iargs.push(("scale", link("rs", "")));
        } else {
            let s = nums(&sc).filter(|x| x.len() == 1 || x.len() == 3);
            let s = s.ok_or_else(|| format!("scale={sc}: a number, x,y,z or a..b"))?;
            iargs.push(("scale", vec3(&s)));
        }
    }
    let align = get("align").unwrap_or_else(|| "z".into());
    if align == "normal" && recipe == "scatter" {
        iargs.push(("rot", link("pts", "rotation")));
    } else if align != "z" {
        return Err(format!("align={align}: z|normal"));
    }
    if let Some(rz) = get("rot_z") {
        if align == "normal" && recipe == "scatter" {
            return Err("rot_z and align=normal cannot be combined".into());
        }
        if rz == "rand" {
            nodes.push(node(
                "rz",
                "random",
                vec![
                    ("min", num(0.0)),
                    ("max", num(TAU)),
                    ("seed", num(seed + 2.0)),
                ],
            ));
            nodes.push(node("rv", "combine", vec![("z", link("rz", ""))]));
            iargs.push(("rot", link("rv", "")));
        } else {
            let d: f64 = rz
                .parse()
                .map_err(|_| format!("rot_z={rz}: rand or degrees"))?;
            iargs.push(("rot", vec3(&[0.0, 0.0, d.to_radians()])));
        }
    }
    nodes.push(node("out", "instance", iargs));
    Ok(GeoGraph {
        nodes,
        out: "out".into(),
    })
}

fn tnum(a: Option<&GeoArg>) -> Option<String> {
    match a? {
        GeoArg::Num(v) => Some(v.iter().map(|x| fnum(*x)).collect::<Vec<_>>().join(",")),
        _ => None,
    }
}
fn ttext(a: Option<&GeoArg>) -> Option<String> {
    match a? {
        GeoArg::Text(t) => Some(t.clone()),
        _ => None,
    }
}

/// The recipe and arguments (non-default, printing order) that expand to exactly `g`.
pub fn compact(g: &GeoGraph) -> Option<(String, Vec<(String, String)>)> {
    if let [p] = &g.nodes[..] {
        if own(&p.kind) || crate::curves::is(&p.kind) {
            let v = |a: &GeoArg| match a {
                GeoArg::Num(v) => v.iter().map(|x| fnum(*x)).collect::<Vec<_>>().join(","),
                GeoArg::Text(t) => t.clone(),
                GeoArg::Link { node, .. } => node.clone(),
            };
            let a = p.args.iter().map(|(k, a)| (k.clone(), v(a))).collect();
            return Some((p.kind.clone(), a));
        }
    }
    let n = |k: &str| g.node(k);
    let mut a: Vec<(String, String)> = vec![];
    let mut put = |k: &str, v: Option<String>| {
        if let Some(v) = v {
            a.push((k.into(), v));
        }
    };
    let recipe = match n("pts").map(|x| x.kind.as_str()) {
        Some("scatter") => {
            let p = n("pts")?;
            let src = n("src")?;
            if src.kind == "object" {
                put("on", ttext(src.arg("obj")));
            }
            put("density", tnum(p.arg("density")));
            put("seed", tnum(p.arg("seed")));
            "scatter"
        }
        Some("line") => {
            let p = n("pts")?;
            put("count", tnum(p.arg("count")));
            put("start", tnum(p.arg("start")));
            put("step", tnum(p.arg("offset")));
            "array"
        }
        Some("grid") => {
            let p = n("pts")?;
            put("nx", tnum(p.arg("vx")));
            put("ny", tnum(p.arg("vy")));
            let (x, y) = (tnum(p.arg("size_x"))?, tnum(p.arg("size_y"))?);
            put("size", Some(format!("{x},{y}")));
            "grid"
        }
        None if n("out")?.kind == "curve_to_mesh" => {
            let path = n("path")?;
            let prof = n("prof")?;
            if path.kind == "curve_circle" {
                put("path", Some("circle".into()));
                put("r", tnum(path.arg("r")));
                put("res", tnum(path.arg("res")));
            } else {
                put("path", Some("line".into()));
                put("from", tnum(path.arg("start")));
                put("to", tnum(path.arg("end")));
            }
            put("thick", tnum(prof.arg("r")));
            put("sides", tnum(prof.arg("res")));
            put("caps", tnum(n("out")?.arg("caps")));
            "tube"
        }
        _ => return None,
    };
    if recipe != "tube" {
        let o = n("obj")?;
        put("inst", ttext(o.arg("obj")));
        let out = n("out")?;
        if recipe != "scatter" {
            if let Some(rs) = n("rs").or(n("rz")) {
                // seed is stored as seed+1 / seed+2 on the random nodes
                let off = if rs.name == "rs" { 1.0 } else { 2.0 };
                if let Some(GeoArg::Num(v)) = rs.arg("seed") {
                    put("seed", Some(fnum(v[0] - off)));
                }
            }
        }
        match out.arg("scale") {
            Some(GeoArg::Link { .. }) => {
                let rs = n("rs")?;
                let (lo, hi) = (tnum(rs.arg("min"))?, tnum(rs.arg("max"))?);
                put("scale", Some(format!("{lo}..{hi}")));
            }
            Some(x) => put("scale", tnum(Some(x))),
            None => {}
        }
        match out.arg("rot") {
            Some(GeoArg::Link { node, socket }) if node == "pts" && socket == "rotation" => {
                put("align", Some("normal".into()))
            }
            Some(GeoArg::Link { .. }) => put("rot_z", Some("rand".into())),
            Some(GeoArg::Num(v)) if v.len() == 3 => put("rot_z", Some(fnum(v[2].to_degrees()))),
            _ => {}
        }
    }
    // order and drop defaults
    let ks = keys(recipe);
    let mut out: Vec<(String, String)> = vec![];
    for k in ks {
        if let Some((_, v)) = a.iter().find(|(x, _)| x == k) {
            let same = default(recipe, k).map(|d| {
                let (dn, vn) = (nums(d), nums(v));
                if dn.is_some() && vn.is_some() {
                    dn == vn
                } else {
                    d == v
                }
            });
            if same != Some(true) {
                out.push((k.to_string(), v.clone()));
            }
        }
    }
    let back = expand(recipe, &out).ok()?;
    (back == *g).then(|| (recipe.to_string(), out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kv(s: &str) -> Vec<(String, String)> {
        s.split_whitespace()
            .map(|t| {
                let (k, v) = t.split_once('=').unwrap();
                (k.to_string(), v.to_string())
            })
            .collect()
    }

    #[test]
    fn recipes_round_trip() {
        for (r, a) in [
            (
                "scatter",
                "on=Ground inst=Pine density=4 seed=3 scale=0.8..1.2 rot_z=rand",
            ),
            ("scatter", "inst=Rock align=normal"),
            ("scatter", "on=G inst=P rot_z=45 scale=2"),
            (
                "array",
                "inst=Post count=12 step=0.5,0,0 seed=2 scale=0.9..1.1",
            ),
            ("grid", "inst=Tile nx=5 ny=4 size=10,8 rot_z=rand"),
            ("tube", "path=circle r=2 res=64 thick=0.05 sides=12"),
            ("tube", "from=0,0,0 to=1,2,3 caps=1"),
        ] {
            let args = kv(a);
            let g = expand(r, &args).unwrap();
            let (r2, a2) = compact(&g).unwrap_or_else(|| panic!("{r} {a}"));
            assert_eq!(r2, r);
            assert_eq!(expand(&r2, &a2).unwrap(), g, "{r} {a} -> {a2:?}");
        }
    }

    #[test]
    fn bad_args_explain() {
        let e = expand("scatter", &kv("on=G density=4")).unwrap_err();
        assert!(e.contains("inst="), "{e}");
        let e = expand("array", &kv("inst=P speed=2")).unwrap_err();
        assert!(e.contains("count"), "{e}");
    }
}

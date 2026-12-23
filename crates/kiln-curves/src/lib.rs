//! # kiln-curves
//!
//! The one-line shapes made from curves that a `geo` line can carry:
//!
//! ```text
//! geo Cable curve path="0,0,1 1,0,0.6 2,0,1" shape=round:0.02
//! geo Road  curve path="-5,0,0 0,2,0 5,0,0" shape=ribbon:3
//! geo Vase  lathe path="0,0 0.12,0 0.2,0.2 0.08,0.35 0.1,0.4" as=smooth
//! geo Hull  loft  path="0,0,0 0,0,2" shapes="box:1,1 round:0.4 round:0.1"
//! geo Sign  text  text="OPEN" size=0.4 depth=0.05 bevel=0.005
//! geo Logo  svg   file="logo.svg" size=1 depth=0.1
//! ```
//!
//! - [`path`]: points, objects, Bezier, NURBS or SVG path data to a fine line;
//! - [`sweep`]: an outline along a path, a line turned round z, one outline into the next;
//! - [`flat`]: clean outlines with holes, their triangles, depth and bevels;
//! - [`text`]: letters of a font, straight or along a path;
//! - [`svg`]: the shapes of an SVG file with their colours.
//!
//! Every value is kept as it was typed, so a line prints back the same. Z is up, metres, the front looks to -y.
pub mod flat;
pub mod path;
pub mod shape;
pub mod svg;
pub mod sweep;
pub mod text;

use kiln_ir::{GeoArg, GeoNode, PrimData};
use path::{Kind, D3};

/// The recipes of this crate.
pub const RECIPES: &[&str] = &["curve", "lathe", "loft", "text", "svg"];

/// Keys of a recipe and what they say, in printing order.
pub fn keys(recipe: &str) -> &'static [(&'static str, &'static str)] {
    const PATH: (&str, &str) = ("path", "points \"x,y,z x,y,z ..\", names of objects \"A,B,C\", or SVG path data \"M0,0 C..\"");
    const AS: (&str, &str) = ("as", "smooth (through the points) | poly (straight) | bezier (p h h p h h p) | nurbs (x,y,z or x,y,z,weight)");
    const RES: (&str, &str) = ("res", "steps between two points (12)");
    const CLOSED: (&str, &str) = ("closed", "1: the end meets the start");
    match recipe {
        "curve" => &[
            PATH,
            AS,
            ("shape", "round:R | ribbon:WIDTH | box:W,H | an outline \"x,y x,y ..\" or \"M..Z\" (round:0.05)"),
            ("size", "scale along the path: 1,0.2 thins out, 0,1,0 is a leaf"),
            ("twist", "degrees over the whole length"),
            ("sides", "of round (16)"),
            RES,
            CLOSED,
            ("caps", "0: open ends"),
        ],
        "lathe" => &[
            ("path", "\"radius,height radius,height ..\" or SVG path data"),
            ("as", "poly (default) | smooth | bezier | nurbs"),
            ("sides", "steps round (64)"),
            ("angle", "degrees (360)"),
            RES,
        ],
        "loft" => &[
            ("shapes", "outlines from start to end: \"box:1,1 round:0.4 round:0.1\""),
            ("path", "from the first to the last (0,0,0 0,0,1)"),
            ("as", "of the path, as for curve; poly also joins the outlines straight"),
            ("at", "where each outline sits, 0 to 1: 0,0.2,1 (evenly)"),
            ("twist", "degrees over the whole length"),
            ("sides", "points of an outline (64)"),
            RES,
            ("caps", "0: open ends"),
        ],
        "text" => &[
            ("text", "what it says; \\n starts a line"),
            ("font", ".ttf or .otf file, or the name of an installed font (a bold sans)"),
            ("size", "height of a line in metres (0.3)"),
            ("depth", "0.05; 0 is flat"),
            ("bevel", "rounded edge in metres (0)"),
            ("align", "left | center | right (center)"),
            ("spacing", "distance of letters (1)"),
            ("line", "distance of lines (1.2)"),
            PATH,
            AS,
            RES,
            CLOSED,
            ("offset", "metres along the path"),
        ],
        "svg" => &[
            ("file", "the .svg file"),
            ("size", "height in metres (1)"),
            ("depth", "0.05; 0 is flat"),
            ("bevel", "rounded edge in metres (0)"),
        ],
        _ => &[],
    }
}

/// What a recipe asks the scene and the disk for.
pub struct World<'a> {
    /// Where an object is, in the space of the object that gets the shape.
    pub object: &'a dyn Fn(&str) -> Option<D3>,
    /// A file next to the scene.
    pub file: &'a dyn Fn(&str) -> Result<Vec<u8>, String>,
}

/// Triangles of one colour; `None` = the material of the object.
#[derive(Clone, Debug, Default)]
pub struct Part {
    pub prim: PrimData,
    /// Linear.
    pub color: Option<[f32; 3]>,
}

/// A shape, and what was left out of it.
#[derive(Clone, Debug, Default)]
pub struct Made {
    pub parts: Vec<Part>,
    pub notes: Vec<String>,
}

/// The arguments of a node, as typed.
pub(crate) struct Args<'a>(&'a GeoNode);

impl Args<'_> {
    pub fn text(&self, k: &str) -> Option<&str> {
        match self.0.arg(k)? {
            GeoArg::Text(t) => Some(t),
            _ => None,
        }
    }
    pub fn nums(&self, k: &str) -> Result<Option<Vec<f64>>, String> {
        let Some(t) = self.text(k) else { return Ok(None) };
        let v: Option<Vec<f64>> = t.split(',').map(|x| x.trim().parse().ok().filter(|x: &f64| x.is_finite())).collect();
        v.map(Some).ok_or_else(|| format!("{k}={t}: {}", self.help(k)))
    }
    pub fn num(&self, k: &str, default: f64, range: std::ops::RangeInclusive<f64>) -> Result<f64, String> {
        let v = match self.nums(k)?.as_deref() {
            None => return Ok(default),
            Some([v]) => *v,
            Some(_) => return Err(format!("{k}: one number; {}", self.help(k))),
        };
        if range.contains(&v) {
            Ok(v)
        } else {
            Err(format!("{k}={v}: {} to {}", range.start(), range.end()))
        }
    }
    pub fn on(&self, k: &str, default: bool) -> Result<bool, String> {
        Ok(match self.text(k) {
            None => default,
            Some("1" | "on" | "true" | "yes") => true,
            Some("0" | "off" | "false" | "no") => false,
            Some(t) => return Err(format!("{k}={t}: 0 or 1")),
        })
    }
    pub fn kind(&self, default: Kind) -> Result<Kind, String> {
        self.text("as").map_or(Ok(default), |t| Kind::parse(t).ok_or_else(|| format!("as={t}: {}", self.help("as"))))
    }
    pub fn res(&self) -> Result<usize, String> {
        Ok(self.num("res", 12.0, 1.0..=200.0)? as usize)
    }
    fn help(&self, k: &str) -> &'static str {
        keys(&self.0.kind).iter().find(|x| x.0 == k).map_or("", |x| x.1)
    }
}

/// Names of objects the node's `path=` goes through.
pub fn names(n: &GeoNode) -> Vec<String> {
    Args(n).text("path").map(path::names).unwrap_or_default()
}

/// Check a node without its files and objects.
///
/// ```
/// let n = kiln_curves::node("curve", &[("path".into(), "0,0,0 1,0".into())]);
/// assert!(kiln_curves::check(&n).unwrap_err().contains("1,0"));
/// assert!(kiln_curves::check(&kiln_curves::node("lathe", &[("path".into(), "0,0 1,0 1,2".into())])).is_ok());
/// ```
pub fn check(n: &GeoNode) -> Result<(), String> {
    let ks = keys(&n.kind);
    if let Some((k, _)) = n.args.iter().find(|a| !ks.iter().any(|k| k.0 == a.0)) {
        let all: Vec<_> = ks.iter().map(|k| k.0).collect();
        return Err(format!("no key '{k}'; {} takes {}", n.kind, all.join(" ")));
    }
    // objects stand anywhere, but not on each other
    let i = std::cell::Cell::new(0.0);
    let w = World {
        object: &|_| {
            i.set(i.get() + 1.0);
            Some([i.get(), i.get() * i.get(), 0.0])
        },
        file: &|_| Err(String::new()),
    };
    match build(n, &w) {
        // the empty message of `file`: everything before it is right
        Err(e) if e.is_empty() => Ok(()),
        r => r.map(|_| ()),
    }
}

/// A node with these arguments.
pub fn node(recipe: &str, args: &[(String, String)]) -> GeoNode {
    let args = keys(recipe).iter().filter_map(|k| args.iter().find(|a| a.0 == k.0));
    GeoNode {
        name: "out".into(),
        kind: recipe.into(),
        args: args.map(|(k, v)| (k.clone(), GeoArg::Text(v.clone()))).collect(),
    }
}

/// Make the shape.
pub fn build(n: &GeoNode, w: &World) -> Result<Made, String> {
    let a = Args(n);
    let mut made = match n.kind.as_str() {
        "curve" => sweep::curve(&a, w),
        "lathe" => sweep::lathe(&a),
        "loft" => sweep::loft(&a, w),
        "text" => text::text(&a, w),
        "svg" => svg::svg(&a, w),
        k => Err(format!("unknown shape {k}")),
    }?;
    made.parts.retain(|p| !p.prim.indices.is_empty());
    if made.parts.is_empty() {
        return Err("nothing to show: the shape has no area".into());
    }
    let bad = |p: &Part| p.prim.positions.iter().flatten().any(|v| !v.is_finite());
    if made.parts.iter().any(bad) {
        return Err("the numbers are too large".into());
    }
    Ok(made)
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub fn make(recipe: &str, args: &[(&str, &str)]) -> Result<Made, String> {
        let v: Vec<_> = args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let w = World {
            object: &|n| Some(if n == "A" { [0.0; 3] } else { [1.0, 0.0, 0.0] }),
            file: &|f| Err(format!("{f}: no such file")),
        };
        build(&node(recipe, &v), &w)
    }

    /// Volume inside the triangles; also checks that every edge has two sides.
    pub fn volume(m: &Made) -> f64 {
        let mut edges = std::collections::HashMap::new();
        let mut v = 0.0;
        for p in m.parts.iter().map(|p| &p.prim) {
            let at = |i: u32| p.positions[i as usize].map(f64::from);
            for t in p.indices.as_chunks::<3>().0 {
                let [a, b, c] = t.map(at);
                v += path::dot(a, path::cross(b, c)) / 6.0;
                let k = |p: D3| p.map(|x| (x * 1e5).round() as i64);
                for (a, b) in [(a, b), (b, c), (c, a)] {
                    *edges.entry((k(a), k(b))).or_insert(0) += 1;
                    *edges.entry((k(b), k(a))).or_insert(0) -= 1;
                }
            }
        }
        let open = edges.values().filter(|n| **n != 0).count();
        assert_eq!(open, 0, "open edges");
        v
    }

    pub fn size(m: &Made) -> [[f32; 3]; 2] {
        let mut b = [[f32::MAX; 3], [f32::MIN; 3]];
        for p in m.parts.iter().flat_map(|p| &p.prim.positions) {
            for i in 0..3 {
                b[0][i] = b[0][i].min(p[i]);
                b[1][i] = b[1][i].max(p[i]);
            }
        }
        b
    }
}

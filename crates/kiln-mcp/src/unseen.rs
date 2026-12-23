//! What was changed and is in no picture yet: whoever says "done" then has not looked at it.
use crate::text::{self, Stmt};
use kiln_ir::Scene;
use kiln_oracle::{CamView, Geo};

/// Things a reply names, and how many of them with their place in the picture.
const NAMED: usize = 2;
const PLACED: usize = 1;

/// What an edit's lines change, as a reply calls it: `Lamp`, `mat Oak`, `world`.
///
/// ```
/// let st = |l: &str| (1, l.to_string());
/// let l = [st("obj Lamp pos=0,0,1"), st("mat Oak rough=0.4"), st("add part=mug name=Mug"), st("rm Old"), st("world strength=1")];
/// assert_eq!(kiln_mcp::unseen::of(&l), ["Lamp", "mat Oak", "Mug", "world"]);
/// ```
pub fn of(st: &[Stmt]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (_, l) in st {
        let t = text::tokens(l);
        let kw = t.first().map(|t| text::keyword(&t.text)).unwrap_or_default();
        let named = t.iter().filter_map(|t| text::kv(&t.text)).find(|k| k.0 == "name").map(|k| text::unquote(k.1));
        let own = t.get(1).filter(|t| text::kv(&t.text).is_none()).map(|t| text::unquote(&t.text));
        let n = match (kw.as_str(), named, own) {
            ("obj" | "light" | "cam" | "key" | "add" | "import", Some(n), _) | ("obj" | "light" | "cam" | "key", None, Some(n)) => n,
            ("mat" | "mesh" | "code" | "geo", _, Some(n)) => format!("{kw} {n}"),
            ("world" | "bloom" | "comp", ..) => kw,
            _ => continue,
        };
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// Where in the picture a thing is, in words.
fn place(c: [f64; 2]) -> &'static str {
    let third = |x: f64| ((x / 33.4) as usize).min(2);
    [
        ["upper left", "top", "upper right"],
        ["left", "middle", "right"],
        ["lower left", "bottom", "lower right"],
    ][third(c[1])][third(c[0])]
}

/// The line of a reply: `not seen yet: Lamp 4% upper left, mat Oak, +3`; one thing alone is named by the reply already.
pub fn line(names: &[String], scene: &Scene, geo: &Geo, cam: Option<&CamView>) -> Option<String> {
    if names.len() < 2 {
        return names.first().map(|_| "not seen yet".into());
    }
    // the last changes first
    let mut said: Vec<String> = vec![];
    let mut placed = 0;
    for n in names.iter().rev().take(NAMED) {
        let i = geo.insts.iter().position(|i| &i.name == n).filter(|_| scene.objects.iter().any(|o| &o.name == n && o.visible));
        let at = match (i, cam) {
            (Some(i), Some(c)) if placed < PLACED => {
                placed += 1;
                let f = kiln_oracle::framing(geo, c, i);
                match f.hidden || f.rect[2] < 0.0 || f.rect[0] > 1.0 || f.rect[3] < 0.0 || f.rect[1] > 1.0 {
                    true => " (outside the picture)".into(),
                    false => format!(" {}% {}", kiln_oracle::report::num(f.frame_pct, if f.frame_pct < 10.0 { 1 } else { 0 }), place(f.center)),
                }
            }
            _ => String::new(),
        };
        said.push(format!("{n}{at}"));
    }
    let more = names.len().saturating_sub(NAMED);
    let more = if more > 0 { format!(", +{more}") } else { String::new() };
    Some(format!("not seen yet: {}{more}", said.join(", ")))
}

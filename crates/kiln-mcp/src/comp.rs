//! `comp` lines in the session: native lowering (fast / pt), edits by node name, `inspect what=comp`.
//!
//! ## Native renders
//!
//! kiln-render hands back view-transformed 8-bit frames, so kiln-comp cannot run on its linear
//! output from here yet (IR_REQUESTS.md asks the render worker for a linear frame). What
//! kiln-render already does before its view transform, exactly as Blender's compositor would, is
//! used instead:
//! - a Glare Bloom (High) on the render as the first node: kiln-render's bloom (`Render.bloom`);
//! - Exposure nodes at the end of the chain: added to the scene exposure (`Render.exposure`,
//!   applied after the compositor, like an Exposure node there).
//!
//! Other nodes are skipped by fast / pt and named in the reply; `render mode=blender` runs the
//! whole graph in Blender's compositor.
use kiln_comp::{Op, Src};
use kiln_ir::Scene;
use std::borrow::Cow;

/// What fast / pt make of a scene's comp graph.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Native {
    /// Nodes the native renderers do not apply.
    pub skipped: Vec<String>,
    /// Nodes they do (bloom, exposure).
    pub applied: Vec<String>,
}

/// `s` with its comp graph lowered for kiln-render, and what was applied / skipped.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender exposure=0.5\nbloom strength=0.4\ncomp b blur size=3\ncomp e exposure ev=-1\n").unwrap();
/// let (low, n) = kiln_mcp::comp::lowered(&s);
/// assert_eq!(low.render.exposure, -0.5);
/// assert!(low.render.comp.is_empty() && low.render.bloom.is_some());
/// assert_eq!((n.applied, n.skipped), (vec!["bloom".to_string(), "e".into()], vec!["b".to_string()]));
/// ```
pub fn lowered(s: &Scene) -> (Cow<'_, Scene>, Native) {
    if s.render.comp.is_empty() {
        let applied = s.render.bloom.iter().map(|_| "bloom".to_string()).collect();
        return (
            Cow::Borrowed(s),
            Native {
                applied,
                ..Default::default()
            },
        );
    }
    let mut out = s.clone();
    out.render.comp.clear();
    out.render.bloom = None;
    let mut n = Native::default();
    let Ok(g) = kiln_lang::comp::graph(&s.render) else {
        return (Cow::Owned(out), n);
    };
    let mut nodes: &[kiln_comp::Node] = &g.nodes;
    if let Some(b) = nodes.first().and_then(kiln_lang::comp::as_bloom) {
        out.render.bloom = Some(b);
        n.applied.push(nodes[0].name.clone());
        nodes = &nodes[1..];
    }
    // trailing exposure nodes, each on the node before it
    let mut tail = vec![];
    let mut end = nodes.len();
    while end > 0 {
        let prev = match end {
            1 if n.applied.is_empty() => Src::Render,
            1 => Src::Node(n.applied[0].clone()),
            _ => Src::Node(nodes[end - 2].name.clone()),
        };
        match &nodes[end - 1].op {
            Op::Exposure { input, ev } if *input == prev => {
                out.render.exposure += ev;
                tail.push(nodes[end - 1].name.clone());
                end -= 1;
            }
            _ => break,
        }
    }
    n.skipped = nodes[..end].iter().map(|x| x.name.clone()).collect();
    tail.reverse();
    n.applied.extend(tail);
    (Cow::Owned(out), n)
}

/// One `!` line when fast / pt skip comp nodes (empty when they apply the whole graph).
///
/// ```
/// let n = kiln_mcp::comp::Native { skipped: vec!["b".into()], applied: vec![] };
/// assert!(kiln_mcp::comp::skip_line(&n).starts_with("\n! comp: fast/pt skip b"));
/// ```
pub fn skip_line(n: &Native) -> String {
    if n.skipped.is_empty() {
        return String::new();
    }
    format!(
        "\n! comp: fast/pt skip {} (they apply a first bloom glare and end exposure nodes); render mode=blender runs the whole graph",
        n.skipped.join(",")
    )
}

// ## Edits

use crate::text::{self, Key};
use std::collections::HashMap;

fn bloom_line(b: &kiln_ir::Bloom) -> String {
    format!(
        "bloom threshold={} smooth={} strength={} size={} max={} sat={} tint={},{},{}",
        b.threshold, b.smooth, b.strength, b.size, b.max, b.sat, b.tint[0], b.tint[1], b.tint[2]
    )
}

/// An edit of node `bloom` that lands on the other spelling: `comp bloom ...` while the scene has a
/// `bloom` line, or `bloom ...` while it has `comp bloom ...`. Returns the line index and its new
/// text (a `comp bloom` edit that a `bloom` line cannot hold, e.g. `quality=medium`, turns the
/// line into `comp bloom glare ...` in the same place: first in the graph).
///
/// ```
/// use kiln_mcp::text::{key, tokens};
/// let lines = vec![("bloom strength=0.5".to_string(), None)];
/// let index = [(key(&tokens(&lines[0].0)).unwrap(), 0)].into_iter().collect();
/// let r = kiln_mcp::comp::route("comp bloom glare size=0.7", &lines, &index).unwrap().unwrap();
/// assert_eq!(r, (0, "bloom threshold=1 smooth=0.1 strength=0.5 size=0.7 max=0 sat=1 tint=1,1,1".into()));
/// let r = kiln_mcp::comp::route("comp bloom glare quality=medium", &lines, &index).unwrap().unwrap();
/// assert_eq!(r.1, "comp bloom glare type=bloom strength=0.5");
/// ```
pub fn route(
    st: &str,
    lines: &[(String, Option<usize>)],
    index: &HashMap<Key, usize>,
) -> Option<Result<(usize, String), String>> {
    let t = text::tokens(st);
    let kw = text::keyword(&t.first()?.text);
    let comp_key = Key::Comp("bloom".into());
    let bloom_key = Key::Single("bloom".into());
    if kw == "comp" && t.get(1).map(|x| x.text.as_str()) == Some("bloom") {
        if index.contains_key(&comp_key) {
            return None;
        }
        let i = *index.get(&bloom_key)?;
        let src = format!("kiln 1\nscene x\n{}\n", lines[i].0);
        let b = kiln_lang::parse(&src).ok()?.render.bloom?;
        let empty = kiln_comp::Graph::default();
        let cur = kiln_lang::comp::compact(&kiln_lang::comp::bloom_node(&b), &empty);
        let merged = text::merge_geo(&text::tokens(&cur), &t);
        let node = match kiln_comp::ir::parse_comp(&merged, &empty) {
            Ok(n) => n,
            Err(e) => return Some(Err(format!("{}: {} ({})", e.code, e.msg, e.hint))),
        };
        let new = match kiln_lang::comp::as_bloom(&node) {
            Some(b2) => bloom_line(&b2),
            None => kiln_lang::comp::compact(&node, &empty),
        };
        return Some(Ok((i, new)));
    }
    if kw == "bloom" && !index.contains_key(&bloom_key) {
        let i = *index.get(&comp_key)?;
        let mut ed = String::from("comp bloom glare");
        for x in &t[1..] {
            let Some((k, v)) = text::kv(&x.text) else {
                continue;
            };
            match k {
                "max" if v.parse::<f32>().is_ok_and(|m| m > 0.0) => {
                    ed += &format!(" clamp=true max={v}")
                }
                "max" => ed += " clamp=false",
                _ => ed += &format!(" {k}={v}"),
            }
        }
        return Some(Ok((
            i,
            text::merge_geo(&text::tokens(&lines[i].0), &text::tokens(&ed)),
        )));
    }
    None
}

// ## inspect what=comp

/// What a fast frame measured, for the review: the frame as fast/pt render it, and the same frame
/// without the native bloom (None when no bloom is applied natively).
pub struct Measured {
    pub with: kiln_oracle::Exposure,
    pub without_bloom: Option<kiln_oracle::Exposure>,
}

fn r2(x: f32) -> String {
    let s = format!("{:.2}", x);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `inspect what=comp`: one line per node, which ones fast/pt apply, then review items, each with
/// an applyable `fix:` edit.
///
/// ```
/// let src = "kiln 1\nscene x\nrender exposure=0\ncomp e exposure ev=5\ncomp l lens dispersion=0.2\n";
/// let s = kiln_lang::parse(src).unwrap();
/// let t = kiln_mcp::comp::inspect(&s, None);
/// assert!(t.starts_with("comp e exposure ev=5\ncomp l lens"), "{t}");
/// assert!(t.contains("fix: comp l lens dispersion=0.02"), "{t}");
/// assert!(t.contains("fix: comp e exposure ev=2"), "{t}");
/// ```
pub fn inspect(s: &Scene, m: Option<&Measured>) -> String {
    let g = match kiln_lang::comp::graph(&s.render) {
        Ok(g) if !g.nodes.is_empty() => g,
        Ok(_) => {
            return "no comp graph (renders go straight to the view transform). add one: comp glow glare type=bloom strength=0.5 (inspect what=help lists the ops)".into()
        }
        Err(e) => return format!("comp graph: {} {} ({})", e.code, e.msg, e.hint),
    };
    let mut out: Vec<String> = Vec::new();
    for (i, n) in g.nodes.iter().enumerate() {
        let prev = kiln_comp::Graph {
            nodes: g.nodes[..i].to_vec(),
        };
        out.push(kiln_lang::comp::compact(n, &prev));
    }
    let (_, nat) = lowered(s);
    let mut l = format!(
        "fast/pt apply: {}",
        if nat.applied.is_empty() {
            "none".into()
        } else {
            nat.applied.join(", ")
        }
    );
    if !nat.skipped.is_empty() {
        l += &format!("; mode=blender only: {}", nat.skipped.join(", "));
    }
    out.push(l);
    out.extend(review(s, &g, m));
    out.join("\n")
}

fn review(s: &Scene, g: &kiln_comp::Graph, m: Option<&Measured>) -> Vec<String> {
    use kiln_comp::{GlareKind, Op};
    let mut items = Vec::new();
    let total_ev: f32 = s.render.exposure
        + g.nodes
            .iter()
            .map(|n| match &n.op {
                Op::Exposure { ev, .. } => *ev,
                _ => 0.0,
            })
            .sum::<f32>();
    for n in &g.nodes {
        match &n.op {
            Op::Glare { glare, .. } if glare.kind == GlareKind::Bloom => {
                // measured: how much of the frame the bloom pushes to white
                let grew = m.and_then(|m| Some(m.with.clip - m.without_bloom.as_ref()?.clip));
                let wide = match grew {
                    Some(d) => d > 5.0 && m.is_some_and(|m| m.with.clip > 8.0),
                    None => glare.strength > 1.5 && glare.threshold < 0.5,
                };
                if wide {
                    let what = match (grew, m) {
                        (Some(d), Some(m)) => format!(
                            "clips {}% of the frame (+{} from bloom)",
                            kiln_oracle::report::num(m.with.clip, 1),
                            kiln_oracle::report::num(d, 1)
                        ),
                        _ => format!(
                            "strength {} over threshold {} glows nearly every pixel",
                            r2(glare.strength),
                            r2(glare.threshold)
                        ),
                    };
                    items.push(format!(
                        "! comp {}: bloom {what}. fix: comp {} glare strength={} threshold={}",
                        n.name,
                        n.name,
                        r2((glare.strength * 0.5).max(0.05)),
                        r2(glare.threshold.max(1.0))
                    ));
                }
            }
            Op::Exposure { ev, .. } => {
                let (blown, crushed) = match m {
                    Some(m) => (m.with.clip > 15.0, m.with.crush > 30.0),
                    None => (total_ev > 3.0, total_ev < -3.0),
                };
                let step = |over: f32| (over.ceil()).max(1.0);
                if blown && *ev > 0.0 {
                    let to = ev - step(total_ev - 2.0).min(*ev);
                    items.push(format!(
                        "! comp {}: exposure ev={} blows out highlights{}. fix: comp {} exposure ev={}",
                        n.name,
                        r2(*ev),
                        m.map(|m| format!(" ({}% clipped)", kiln_oracle::report::num(m.with.clip, 1))).unwrap_or_default(),
                        n.name,
                        r2(to)
                    ));
                } else if crushed && *ev < 0.0 {
                    let to = ev + step(-total_ev - 2.0).min(-ev);
                    items.push(format!(
                        "! comp {}: exposure ev={} crushes shadows{}. fix: comp {} exposure ev={}",
                        n.name,
                        r2(*ev),
                        m.map(|m| format!(
                            " ({}% black)",
                            kiln_oracle::report::num(m.with.crush, 1)
                        ))
                        .unwrap_or_default(),
                        n.name,
                        r2(to)
                    ));
                }
            }
            Op::Lens { dispersion, .. } if *dispersion > 0.03 => {
                items.push(format!(
                    "! comp {}: lens dispersion={} splits edges into colour fringes; text and thin lines stop reading above ~0.03. fix: comp {} lens dispersion=0.02",
                    n.name,
                    r2(*dispersion),
                    n.name
                ));
            }
            _ => {}
        }
    }
    items
}

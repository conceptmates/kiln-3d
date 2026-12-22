//! `comp` lines in the session: native lowering (fast / pt), edits by node name, `inspect what=comp`.
//!
//! ## Native renders
//!
//! kiln-render runs the whole graph on the linear image, before exposure and the view transform, as
//! Blender's compositor does. A graph that is only a first Glare Bloom (High) and Exposure nodes at the
//! end is written as the scene's bloom and exposure instead ([`lowered`]): the same image from the
//! renderer's own bloom, without copying the frame to the compositor.
use kiln_comp::{Op, Src};
use kiln_ir::Scene;
use std::borrow::Cow;

/// `s` as kiln-render gets it: a bloom + end exposure graph as `Render.bloom` / `Render.exposure`, any
/// other graph as it is.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender exposure=0.5\nbloom strength=0.4\ncomp e exposure ev=-1\n").unwrap();
/// let low = kiln_mcp::comp::lowered(&s);
/// assert_eq!(low.render.exposure, -0.5);
/// assert!(low.render.comp.is_empty() && low.render.bloom.is_some());
/// let s = kiln_lang::parse("kiln 1\nscene s\nbloom strength=0.4\ncomp b blur size=3\ncomp e exposure ev=-1\n").unwrap();
/// assert_eq!(*kiln_mcp::comp::lowered(&s), s);
/// ```
pub fn lowered(s: &Scene) -> Cow<'_, Scene> {
    if s.render.comp.is_empty() {
        return Cow::Borrowed(s);
    }
    // a graph that does not parse goes on too: the render fails with its error
    let Ok(g) = kiln_lang::comp::graph(&s.render) else {
        return Cow::Borrowed(s);
    };
    let mut out = s.clone();
    out.render.comp.clear();
    out.render.bloom = None;
    let mut prev = Src::Render;
    for (i, n) in g.nodes.iter().enumerate() {
        match (&n.op, kiln_lang::comp::as_bloom(n)) {
            (_, Some(b)) if i == 0 => out.render.bloom = Some(b),
            (Op::Exposure { input, ev }, _) if *input == prev => out.render.exposure += ev,
            _ => return Cow::Borrowed(s),
        }
        prev = Src::Node(n.name.clone());
    }
    Cow::Owned(out)
}

/// `s` with its first bloom node at strength 0 (None when it has none), for measuring what the bloom adds.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nbloom strength=0.4\ncomp b blur in=bloom size=3\n").unwrap();
/// assert_eq!(kiln_mcp::comp::without_bloom(&s).unwrap().render.bloom.unwrap().strength, 0.0);
/// ```
pub fn without_bloom(s: &Scene) -> Option<Scene> {
    let mut out = s.clone();
    if let Some(b) = &mut out.render.bloom {
        b.strength = 0.0;
        return Some(out);
    }
    let g = kiln_lang::comp::graph(&s.render).ok()?;
    let i = g.nodes.iter().position(
        |n| matches!(&n.op, Op::Glare { glare, .. } if glare.kind == kiln_comp::GlareKind::Bloom),
    )?;
    let mut n = g.nodes[i].clone();
    if let Op::Glare { glare, .. } = &mut n.op {
        glare.strength = 0.0;
    }
    let before = kiln_comp::Graph {
        nodes: g.nodes[..i].to_vec(),
    };
    *out.render.comp.get_mut(i)? = kiln_lang::comp::compact(&n, &before);
    Some(out)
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
/// without its bloom (None when it has none).
pub struct Measured {
    pub with: kiln_oracle::Exposure,
    pub without_bloom: Option<kiln_oracle::Exposure>,
}

fn r2(x: f32) -> String {
    let s = format!("{:.2}", x);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `inspect what=comp`: one line per node, where the graph runs, then review items, each with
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
    out.push("fast, pt and mode=blender run the whole graph".into());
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

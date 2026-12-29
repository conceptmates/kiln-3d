//! `comp` lines: the compositor graph (kiln-comp's nodes and `comp` syntax; see `docs/COMP.md`).
//!
//! One node per line, in evaluation order, the last one is the output:
//! `comp <name> <op> [key=value ...]`. The `bloom` line, when present, is node `bloom` (a Glare
//! Bloom at High quality on the render) ahead of the `comp` lines, so old files keep their meaning
//! and `comp bloom glare ...` edits it.
//!
//! Lines are parsed by kiln-comp's own parser and stored canonically (only the keys that differ
//! from the defaults, `in=` only when it is not the previous node).
//!
//! ```
//! let src = "kiln 1\nscene s\nbloom threshold=0.9 strength=0.5\ncomp g blur size=4\ncomp e exposure ev=-0.5\n";
//! let s = kiln_lang::parse(src).unwrap();
//! assert_eq!(s.render.comp, ["comp g blur size=4,4", "comp e exposure ev=-0.5"]);
//! let g = kiln_lang::comp::graph(&s.render).unwrap();
//! let names: Vec<&str> = g.nodes.iter().map(|n| n.name.as_str()).collect();
//! assert_eq!(names, ["bloom", "g", "e"]);
//! assert_eq!(kiln_lang::print(&s), kiln_lang::canonical(src).unwrap());
//! ```
use crate::lex::Tok;
use crate::Error;
use kiln_comp::ir::{parse_comp, print_comp};
use kiln_comp::{Glare, GlareKind, Graph, Node, Op, Quality, Src};
use kiln_ir::{Bloom, Render};

/// `comp` lines of one file, in order.
#[derive(Default)]
pub(crate) struct Acc {
    lines: Vec<Line>,
}

struct Line {
    no: usize,
    col: usize,
    text: String,
    /// key -> column, to point errors at the key
    keys: Vec<(String, usize)>,
}

/// Collect one `comp` line (positional words and `key=value` pairs, as lexed).
pub(crate) fn line(no: usize, kw_col: usize, pos: &[Tok], kv: &[(Tok, Tok)], acc: &mut Acc) {
    let mut text = String::from("comp");
    for t in pos {
        text.push(' ');
        text.push_str(&t.text);
    }
    for (k, v) in kv {
        text.push_str(&format!(" {}={}", k.text, v.text));
    }
    acc.lines.push(Line {
        no,
        col: pos.first().map_or(kw_col, |t| t.col),
        text,
        keys: kv.iter().map(|(k, _)| (k.text.clone(), k.col)).collect(),
    });
}

/// Check the lines against kiln-comp (after the `bloom` node, if any) and return them canonical.
pub(crate) fn finish(acc: &Acc, bloom: Option<&Bloom>, errs: &mut Vec<Error>) -> Vec<String> {
    let mut g = Graph::default();
    if let Some(b) = bloom {
        g.nodes.push(bloom_node(b));
    }
    let mut out = vec![];
    for l in &acc.lines {
        let at = |msg: &str| {
            l.keys
                .iter()
                .find(|(k, _)| msg.contains(&format!("{k}=")) || msg.contains(&format!("'{k}'")))
                .map_or(l.col, |(_, c)| *c)
        };
        if bloom.is_some() && line_name(&l.text) == Some("bloom") {
            errs.push(Error::new(
                l.no,
                l.col,
                "comp node 'bloom' is the bloom line",
                "edit the bloom line, or give this node another name",
            ));
            continue;
        }
        let n = match parse_comp(&l.text, &g) {
            Ok(n) => n,
            Err(e) => {
                errs.push(Error::new(l.no, at(&e.msg), e.msg, e.hint));
                continue;
            }
        };
        for s in n.op.sources() {
            if let Src::Node(r) = s {
                if !g.nodes.iter().any(|m| &m.name == r) {
                    let names: Vec<&str> = g.nodes.iter().map(|m| m.name.as_str()).collect();
                    errs.push(Error::new(
                        l.no,
                        at(&format!("={r}")),
                        format!("comp {}: no earlier comp node '{r}'", n.name),
                        if names.is_empty() {
                            "inputs: render, a layer (depth, normal, color, glow, sky, shadow, mask:OBJECT, mat:MATERIAL), a number or r,g,b[,a]".to_string()
                        } else {
                            format!(
                                "inputs: render, {}, a layer (depth, mask:OBJECT, ...), a number or r,g,b[,a]",
                                names.join(", ")
                            )
                        },
                    ));
                }
            }
        }
        if let Op::Glare { glare, .. } = &n.op {
            if glare.kind == GlareKind::FogGlow {
                errs.push(Error::new(
                    l.no,
                    at("type="),
                    "E_COMP_UNSUPPORTED: glare type=fog_glow is not implemented in kiln yet",
                    format!("use type=bloom (Blender's replacement): {}", fog_fix(&n)),
                ));
                continue;
            }
        }
        out.push(compact(&n, &g));
        g.nodes.push(n);
    }
    out
}

/// The Bloom line a Fog Glow line should become.
fn fog_fix(n: &Node) -> String {
    let mut b = n.clone();
    if let Op::Glare { glare, .. } = &mut b.op {
        glare.kind = GlareKind::Bloom;
    }
    compact(&b, &Graph::default())
}

/// The effective graph of `r`: node `bloom` (from the `bloom` line) then the `comp` lines.
pub fn graph(r: &Render) -> Result<Graph, kiln_comp::Error> {
    let mut g = Graph::default();
    if let Some(b) = &r.bloom {
        g.nodes.push(bloom_node(b));
    }
    for l in &r.comp {
        let n = parse_comp(l, &g)?;
        g.nodes.push(n);
    }
    g.validate()?;
    Ok(g)
}

/// The `bloom` line as a comp node (Blender's Glare, Bloom, High).
///
/// ```
/// let n = kiln_lang::comp::bloom_node(&kiln_ir::Bloom::default());
/// assert_eq!(kiln_lang::comp::compact(&n, &Default::default()), "comp bloom glare type=bloom quality=high");
/// ```
pub fn bloom_node(b: &Bloom) -> Node {
    let mut g = Glare::bloom(b.threshold, b.smooth, b.strength, b.size);
    g.clamp = b.max > 0.0;
    if b.max > 0.0 {
        g.maximum = b.max;
    }
    g.saturation = b.sat;
    g.tint = b.tint;
    Node {
        name: "bloom".into(),
        op: Op::Glare {
            input: Src::Render,
            glare: g,
        },
    }
}

/// The `bloom` line for a node, when it is one (Glare Bloom, High, on the render).
///
/// ```
/// use kiln_lang::comp::{as_bloom, bloom_node};
/// let b = kiln_ir::Bloom { strength: 0.4, max: 2.0, ..Default::default() };
/// assert_eq!(as_bloom(&bloom_node(&b)), Some(b));
/// ```
pub fn as_bloom(n: &Node) -> Option<Bloom> {
    let Op::Glare {
        input: Src::Render,
        glare: g,
    } = &n.op
    else {
        return None;
    };
    if g.kind != GlareKind::Bloom || g.quality != Quality::High || (g.clamp && g.maximum <= 0.0) {
        return None;
    }
    Some(Bloom {
        threshold: g.threshold,
        smooth: g.smoothness,
        strength: g.strength,
        size: g.size,
        max: if g.clamp { g.maximum } else { 0.0 },
        sat: g.saturation,
        tint: g.tint,
    })
}

/// `n` as a `comp` line with only the keys that matter (after the nodes of `prev`).
///
/// ```
/// let g = kiln_comp::Graph::parse("comp a exposure ev=1\ncomp b blur in=a size=2 type=gauss").unwrap();
/// let prev = kiln_comp::Graph { nodes: vec![g.nodes[0].clone()] };
/// assert_eq!(kiln_lang::comp::compact(&g.nodes[1], &prev), "comp b blur size=2,2");
/// ```
pub fn compact(n: &Node, prev: &Graph) -> String {
    let full = print_comp(n);
    // compare against the printed node (printing rounds), so equal means "same line"
    let Ok(canon) = parse_comp(&full, prev) else {
        return full;
    };
    let mut toks: Vec<&str> = full.split_whitespace().collect();
    let mut i = 3;
    while i < toks.len() {
        let mut t = toks.clone();
        t.remove(i);
        if parse_comp(&t.join(" "), prev).is_ok_and(|m| m == canon) {
            toks = t;
        } else {
            i += 1;
        }
    }
    toks.join(" ")
}

/// Node name of a `comp` line.
pub fn line_name(line: &str) -> Option<&str> {
    let mut w = line.split_whitespace();
    (w.next() == Some("comp")).then(|| w.next()).flatten()
}

/// `inspect what=help` section.
pub fn help() -> String {
    "comp <name> <op> key=value ...: compositor nodes, in order, last = output, before the view transform (Blender's); \
     inputs (in= b= fac= bg= fg= mask= value=): render, an earlier node, a picture layer (depth, normal, color, glow, sky, shadow, mask:OBJECT, mat:MATERIAL; help topic layers), a number or r,g,b[,a]; in= defaults to the previous node; \
     the bloom line is node `bloom` (Glare Bloom High) ahead of them; rm comp <name>
  glare type=bloom|streaks|ghosts|simple_star quality=high|medium|low threshold=1 smooth=0.1 strength=1 size=0.5 sat=1 tint=1,1,1 clamp=false max=10 (streaks=4 angle=0 iterations=3 fade=0.9 colmod=0.25 diagonal=true); fog_glow: not yet (use bloom)
  blur size=x[,y] px type=gauss|fast|box|tent|quad|cubic|catrom|mitch extend=false
  filter type=soften|sharpen|sharpen_diamond|laplace|sobel|prewitt|kirsch|shadow fac=1
  mix b= fac=0.5 blend=mix|add|multiply|screen|overlay|subtract|divide|difference|exclusion|darken|lighten|dodge|burn|hue|saturation|value|color|soft_light|linear_light clamp=false
  exposure ev=0 | bright_contrast bright=0 contrast=0 | hsv hue=0.5 sat=1 val=1 fac=1
  color_balance mode=lgg lift=0 gamma=1 gain=1 lift_color= gamma_color= gain_color= | mode=cdl offset power slope (+_color) | mode=whitepoint in_temp in_tint out_temp out_tint
  curves c=x:y,... r= g= b= black=0,0,0 white=1,1,1 film_like=false fac=1
  lens type=radial|horizontal distort=0 dispersion=0 fit=false
  ellipse_mask|box_mask mask=0 value=1 op=add|subtract|multiply|not pos=0.5,0.5 size=0.2,0.1 rot=0
  alpha_over bg= fg=1,1,1,1 fac=1 mode=over|disjoint|conjoint straight=false
  math b=0.5 c=0.5 op=add|subtract|multiply|divide|power|minimum|maximum|less_than|... (Blender's 41) clamp=false | vector_math b=0 c=0 scale=1 op=add|cross|dot|length|normalize|... (30)
  map_range type=float|vector interp=linear|stepped|smoothstep|smootherstep from_min=0 from_max=1 to_min=0 to_max=1 steps=4 clamp=true
  lens look: vignette amount=0.35 size=0.3 soft=0.9 | grain amount=0.2 size=1.6 color=0.3 seed=0 | flare light=<name>|at=x,y strength=0.3 size=1 tint=1,1,1 | dirt threshold=1 strength=0.6 size=0.9 scale=1 seed=0 | halation, anamorphic: glare with other defaults
  fast, pt and mode=blender run the whole graph"
        .into()
}

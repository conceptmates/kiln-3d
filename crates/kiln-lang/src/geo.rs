//! `geo` lines: a Geometry Nodes graph on an object (evaluated by kiln-geo).
//!
//! - recipe, one line: `geo Trees scatter on=Ground inst=Pine density=4 seed=3 scale=0.8..1.2 rot_z=rand`
//! - node lines, one node each, the last is the output:
//!   `geo Trees g=grid size_x=10 size_y=10` / `geo Trees p=scatter mesh=g density=4` /
//!   `geo Trees i=instance points=p inst=t rot=p.rotation`
//!
//! A node input takes numbers (`1`, `1,2,3`; rotations in degrees), a name (enum value, object)
//! or a link: another node's name, `node.socket` for a second output.
use crate::lex::{unquote, Tok};
use crate::print::{name, quote};
use crate::Error;
use kiln_geo::nodes::{spec, Ty, SPECS};
use kiln_geo::recipe;
use kiln_ir::{GeoArg, GeoGraph, GeoNode};

/// One object's graph while parsing.
#[derive(Default)]
pub(crate) struct Acc {
    pub graph: GeoGraph,
    pub first: usize,
    recipe: bool,
    /// (line, col, node, socket) links to check once every node is known.
    links: Vec<(usize, usize, String, String)>,
    /// (line, col, object) references to check.
    pub objs: Vec<(usize, usize, String)>,
}

fn is_node_name(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn nums(s: &str) -> Option<Vec<f64>> {
    let v: Option<Vec<f64>> = s
        .split(',')
        .map(|x| match x.trim() {
            "true" | "yes" => Some(1.0),
            "false" | "no" => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| v.is_finite()),
        })
        .collect();
    v.filter(|v| v.len() == 1 || v.len() == 3)
}

fn kinds() -> String {
    SPECS.iter().map(|s| s.kind).collect::<Vec<_>>().join(" ")
}

/// Parse one `geo` line into `acc` (`pos[0]` is the object name).
pub(crate) fn line(
    no: usize,
    pos: &[Tok],
    kv: &[(Tok, Tok)],
    acc: &mut Acc,
    errs: &mut Vec<Error>,
) {
    let hint =
        "geo <obj> scatter|place|terrain|array|grid|tube|curve|lathe|loft|text|svg key=value..., or geo <obj> <node>=<kind> key=value...";
    if acc.first == 0 {
        acc.first = no;
    }
    // recipe line
    if let Some(rt) = pos.get(1) {
        let r = unquote(rt, no).unwrap_or_default();
        for t in pos.iter().skip(2) {
            errs.push(Error::new(
                no,
                t.col,
                format!("unexpected '{}'", t.text),
                hint,
            ));
        }
        if !acc.graph.nodes.is_empty() {
            errs.push(Error::new(
                no,
                rt.col,
                "this object already has a geo graph",
                "one recipe line per object, or node lines only; `rm geo <obj>` first",
            ));
            return;
        }
        let args: Vec<(String, String)> = kv
            .iter()
            .map(|(k, v)| (k.text.to_lowercase(), unquote(v, no).unwrap_or_default()))
            .collect();
        match recipe::expand(&r, &args) {
            Ok(g) => {
                for n in &g.nodes {
                    let names = match n.kind.as_str() {
                        "place" => kiln_geo::place::names(n),
                        k if kiln_geo::curves::is(k) => kiln_geo::kiln_curves::names(n),
                        _ => vec![],
                    };
                    for o in names {
                        let used = |v: &Tok| unquote(v, no).is_ok_and(|t| t.contains(&o));
                        let col = kv
                            .iter()
                            .find(|(_, v)| used(v))
                            .map_or(rt.col, |(k, _)| k.col);
                        acc.objs.push((no, col, o));
                    }
                }
                for n in &g.nodes {
                    if let Some(GeoArg::Text(o)) = n.arg("obj") {
                        let col = kv
                            .iter()
                            .find(|(_, v)| unquote(v, no).ok().as_deref() == Some(o))
                            .map_or(rt.col, |(k, _)| k.col);
                        acc.objs.push((no, col, o.clone()));
                    }
                }
                acc.graph = g;
                acc.recipe = true;
            }
            Err(e) => {
                let h = if recipe::RECIPES.contains(&r.as_str()) {
                    format!("{r} takes {}", recipe::keys(&r).join(" "))
                } else {
                    format!(
                        "recipes: {}; or <node>=<kind> with kinds {}",
                        recipe::RECIPES.join(" "),
                        kinds()
                    )
                };
                errs.push(Error::new(no, rt.col, e, h));
            }
        }
        return;
    }
    let Some((nt, kt)) = kv.first() else {
        errs.push(Error::new(
            no,
            pos.first().map_or(1, |t| t.col),
            "geo needs a recipe or a node",
            hint,
        ));
        return;
    };
    if acc.recipe {
        errs.push(Error::new(
            no,
            nt.col,
            "this object already has a geo recipe",
            "a recipe is the whole graph; `rm geo <obj>` to write nodes",
        ));
        return;
    }
    let nname = nt.text.clone();
    if !is_node_name(&nname) {
        errs.push(Error::new(
            no,
            nt.col,
            format!("bad node name '{nname}'"),
            "letters, digits and _",
        ));
        return;
    }
    if acc.graph.node(&nname).is_some() {
        errs.push(Error::new(
            no,
            nt.col,
            format!("second node '{nname}'"),
            "node names are unique per object",
        ));
        return;
    }
    let kind = kt.text.to_lowercase();
    let Some(sp) = spec(&kind) else {
        errs.push(Error::new(
            no,
            kt.col,
            format!("unknown node kind '{kind}'"),
            format!("kinds: {}", kinds()),
        ));
        return;
    };
    let mut node = GeoNode {
        name: nname.clone(),
        kind: kind.clone(),
        args: vec![],
    };
    for (k, v) in &kv[1..] {
        let key = k.text.to_lowercase();
        let Some(inp) = sp.input(&key) else {
            let keys: Vec<&str> = sp.ins.iter().map(|i| i.key).collect();
            errs.push(Error::new(
                no,
                k.col,
                format!("{kind} has no input '{key}'"),
                format!(
                    "{kind} takes {}",
                    if keys.is_empty() {
                        "nothing".into()
                    } else {
                        keys.join(" ")
                    }
                ),
            ));
            continue;
        };
        let raw = unquote(v, no).unwrap_or_default();
        let link = |errs: &mut Vec<Error>, acc: &mut Acc| -> Option<GeoArg> {
            let (n, s) = raw.split_once('.').unwrap_or((raw.as_str(), ""));
            if !is_node_name(n) || (!s.is_empty() && !is_node_name(s)) {
                errs.push(Error::new(
                    no,
                    v.col,
                    format!("{key}={raw}: not a number or a node"),
                    "numbers (1 or x,y,z) or a node name (node.socket for another output)",
                ));
                return None;
            }
            acc.links.push((no, v.col, n.to_string(), s.to_string()));
            Some(GeoArg::Link {
                node: n.into(),
                socket: s.into(),
            })
        };
        let arg = match inp.ty {
            Ty::Geo => link(errs, acc),
            Ty::Obj => {
                acc.objs.push((no, v.col, raw.clone()));
                Some(GeoArg::Text(raw.clone()))
            }
            Ty::Name => Some(GeoArg::Text(raw.clone())),
            Ty::Enum(opts) => {
                let l = raw.to_lowercase();
                if opts.contains(&l.as_str()) {
                    Some(GeoArg::Text(l))
                } else {
                    errs.push(Error::new(
                        no,
                        v.col,
                        format!("{key}={raw}: unknown"),
                        format!("one of {}", opts.join(" ")),
                    ));
                    None
                }
            }
            Ty::Rot => match nums(&raw) {
                Some(n) => Some(GeoArg::Num(n.into_iter().map(f64::to_radians).collect())),
                None => link(errs, acc),
            },
            _ => match nums(&raw) {
                Some(n) => Some(GeoArg::Num(n)),
                None => link(errs, acc),
            },
        };
        if let Some(a) = arg {
            node.args.retain(|(x, _)| *x != key);
            node.args.push((key, a));
        }
    }
    acc.graph.nodes.push(node);
    acc.graph.out = nname;
}

/// Check links once all lines are read.
pub(crate) fn finish(acc: &Acc, errs: &mut Vec<Error>) {
    for (no, col, n, s) in &acc.links {
        match acc.graph.node(n) {
            None => {
                let names: Vec<&str> = acc.graph.nodes.iter().map(|x| x.name.as_str()).collect();
                errs.push(Error::new(
                    *no,
                    *col,
                    format!("no node '{n}' on this object"),
                    format!("nodes: {}", names.join(" ")),
                ));
            }
            Some(x) => {
                let sp = spec(&x.kind).expect("checked kind");
                if sp.out(s).is_none() {
                    let outs: Vec<&str> = sp.outs.iter().map(|(k, _)| *k).collect();
                    errs.push(Error::new(
                        *no,
                        *col,
                        format!("{} has no output '{s}'", x.kind),
                        format!("outputs: {}", outs.join(" ")),
                    ));
                }
            }
        }
    }
}

fn fnum(v: f64) -> String {
    format!("{v}")
}

/// The `geo` lines of object `obj`.
/// The `.kiln` lines of `obj`'s graph: one recipe line when the graph is a recipe's, else one
/// line per node, the output node last.
pub fn print(obj: &str, g: &GeoGraph) -> String {
    let mut out = String::new();
    if let Some((r, args)) = recipe::compact(g) {
        out += &format!("geo {} {r}", name(obj));
        for (k, v) in args {
            let plain = |c: char| c.is_ascii_alphanumeric() || "_:,.-".contains(c);
            let whole = matches!(r.as_str(), "place" | "terrain") || kiln_geo::curves::is(&r);
            let v = if whole && !v.is_empty() && v.chars().all(plain) {
                v
            } else if whole {
                quote(&v)
            } else if matches!(k.as_str(), "on" | "inst") {
                name(&v)
            } else {
                v
            };
            out += &format!(" {k}={v}");
        }
        out.push('\n');
        return out;
    }
    let mut order: Vec<&GeoNode> = g.nodes.iter().filter(|n| n.name != g.out).collect();
    order.extend(g.nodes.iter().filter(|n| n.name == g.out));
    for n in order {
        out += &format!("geo {} {}={}", name(obj), n.name, n.kind);
        let sp = spec(&n.kind);
        for (k, a) in &n.args {
            let rot = sp.and_then(|s| s.input(k)).is_some_and(|i| i.ty == Ty::Rot);
            let v = match a {
                GeoArg::Num(v) if rot => v
                    .iter()
                    .map(|x| recipe::fnum(x.to_degrees()))
                    .collect::<Vec<_>>()
                    .join(","),
                GeoArg::Num(v) => v.iter().map(|x| fnum(*x)).collect::<Vec<_>>().join(","),
                GeoArg::Text(t) => name(t),
                GeoArg::Link { node, socket } if socket.is_empty() => node.clone(),
                GeoArg::Link { node, socket } => format!("{node}.{socket}"),
            };
            out += &format!(" {k}={v}");
        }
        out.push('\n');
    }
    out
}

/// `inspect what=help` text for geo lines.
pub fn help() -> String {
    format!(
        "geo <obj> <recipe> ...: Geometry Nodes on obj (result replaces its mesh; Blender's hashes, so seeds match)\n\
         \x20 scatter on=Ground inst=Pine density=4 seed=3 scale=0.8..1.2 rot_z=rand|deg align=z|normal\n\
         \x20 place on=Ground inst=Oak:3,Birch density=0.2 min=2 size=0.7..1.3 slope=0..30 avoid=Road:1.5 near=Rock:0.8 fade=30,200 (also count tilt align sink height mask patch seed); trees, bushes, grass: tint=0.4 tint_by=place (groves of 40 m, grass tint_by=place,8)\n\
         \x20 terrain size=4000 seed=7 form=ridge|peaks|hills|valley|island|plain rock=cliff snow=0.6 (also height from erode grass sun wind detail cells); place mask=grass|snow|scree|rock grows on it\n\
         \x20 array inst=Post count=10 step=1,0,0 start=x,y,z scale= rot_z= seed=\n\
         \x20 grid inst=Tile nx=5 ny=5 size=10,10 scale= rot_z= seed=\n\
         \x20 tube path=circle r=2 res=64 | path=line from=x,y,z to=x,y,z; thick=0.1 sides=8 caps=0|1\n\
         geo <obj> <shape> ...: a solid from curves, no other object needed (points \"x,y,z x,y,z\", objects \"A,B,C\" or SVG path data)\n\
         \x20 curve path=\"0,0,1 1,0,0.6 2,0,1\" as=smooth|poly|bezier|nurbs shape=round:0.02|ribbon:3|box:0.2,0.1|\"x,y ..\" size=1,0.2 twist=360 closed=1 (also sides res caps)\n\
         \x20 lathe path=\"0,0 0.12,0 0.2,0.2 0.08,0.35 0.1,0.4\" (radius,height) as=poly|smooth sides=64 angle=360\n\
         \x20 loft shapes=\"box:1,1 round:0.4 round:0.1\" path=\"0,0,0 0,0,2\" at=0,0.3,1 twist=\n\
         \x20 text text=\"OPEN\" font= size=0.4 depth=0.05 bevel=0.005 align=left|center|right path=.. offset= (also spacing line)\n\
         \x20 svg file=\"logo.svg\" size=1 depth=0.1 bevel=0.01 (its colours, unless the object has mat=)\n\
         \x20 text and svg stand upright and look to -y; a point given twice is a corner\n\
         geo <obj> <node>=<kind> in=value ...: one node per line, last = output; value = numbers, name or node[.output]\n{}",
        kiln_geo::nodes::help()
    )
}

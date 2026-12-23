//! The material's own pictures in its graph: `image(base_tex, p)` and `tex_uv`. The nodes that stand for them become
//! ordinary ones as soon as the material is known, so no engine has to know them.
use kiln_ir::{Filter, MatArg, MatGraph, MatNode, Material, TexSlot, Wrap};
use std::borrow::Cow;

/// The slots a graph can read, by their key on the line: `image(base_tex, p)`.
///
/// ```
/// assert_eq!(kiln_mat::own_slot("normal_tex"), Some(kiln_ir::TexSlot::Normal));
/// assert_eq!(kiln_mat::own_slot("wood.png"), None);
/// ```
pub fn own_slot(word: &str) -> Option<TexSlot> {
    let key = word.strip_suffix("_tex")?;
    [TexSlot::Base, TexSlot::Mr, TexSlot::Normal, TexSlot::Emit, TexSlot::Height].into_iter().find(|s| s.key() == key)
}

fn slot_of(n: &MatNode) -> Option<TexSlot> {
    match n.arg("file") {
        Some(MatArg::Text(w)) if n.kind == "image" => own_slot(w),
        _ => None,
    }
}

/// `g` with the pictures of `m` in it: each `image(base_tex, p)` is the picture on the line times the line's own number for
/// it (`base=`, `rough=`, `metal=`, `normal_scale=`, `emit=`), or that number alone where the line has no picture.
///
/// ```
/// let mut m = kiln_ir::Material::new(kiln_ir::Id(0), "");
/// m.rough = 0.5;
/// let g = kiln_mat::graph("rough = image(mr_tex, tex_uv*2).color.y", &[]).unwrap();
/// // no picture: the number on the line
/// assert_eq!(kiln_mat::with_pictures(&g, &m).out("rough"), Some(&kiln_ir::MatArg::F(0.5)));
/// ```
pub fn with_pictures<'a>(g: &'a MatGraph, m: &Material) -> Cow<'a, MatGraph> {
    if !g.nodes.iter().any(|n| n.kind == "tex_uv" || slot_of(n).is_some()) {
        return Cow::Borrowed(g);
    }
    let mut o = MatGraph { src: g.src.clone(), ..Default::default() };
    // per old node: its main output and the next ones
    let mut now: Vec<[MatArg; 3]> = Vec::with_capacity(g.nodes.len());
    for n in &g.nodes {
        let args: Vec<(String, MatArg)> = n.args.iter().map(|(k, a)| (k.clone(), moved(a, &now))).collect();
        let made = match slot_of(n) {
            _ if n.kind == "tex_uv" => {
                let uv = add(&mut o, "uv", vec![]);
                let a = tex_uv(&mut o, uv, m);
                [a.clone(), a.clone(), a]
            }
            Some(slot) => {
                let p = args.iter().find(|a| a.0 == "p").map_or(MatArg::F(0.0), |a| a.1.clone());
                picture(&mut o, m, slot, p)
            }
            None => {
                o.nodes.push(MatNode { kind: n.kind.clone(), args });
                let node = o.nodes.len() as u32 - 1;
                [0, 1, 2].map(|out| MatArg::N { node, out, comp: 0 })
            }
        };
        now.push(made);
    }
    o.outs = g.outs.iter().map(|(k, a)| (k.clone(), moved(a, &now))).collect();
    Cow::Owned(o)
}

/// An argument of the old graph in the new one.
fn moved(a: &MatArg, now: &[[MatArg; 3]]) -> MatArg {
    let MatArg::N { node, out, comp } = a else { return a.clone() };
    match (&now[*node as usize][usize::from(*out).min(2)], *comp) {
        (x, 0) => x.clone(),
        (MatArg::N { node, out, .. }, comp) => MatArg::N { node: *node, out: *out, comp },
        (MatArg::V(v), c) => MatArg::F(v[usize::from(c) - 1]),
        (x, _) => x.clone(),
    }
}

/// The node `kind` once: the same twice is one.
fn add(o: &mut MatGraph, kind: &str, args: Vec<(&str, MatArg)>) -> MatArg {
    let n = MatNode { kind: kind.into(), args: args.into_iter().map(|(k, a)| (k.into(), a)).collect() };
    let node = o.nodes.iter().position(|x| *x == n).unwrap_or_else(|| {
        o.nodes.push(n);
        o.nodes.len() - 1
    });
    MatArg::N { node: node as u32, out: 0, comp: 0 }
}

/// `uv` as the pictures on the line see it: moved, turned and repeated (`tex_repeat=`). A line counts v from the top.
fn tex_uv(o: &mut MatGraph, uv: MatArg, m: &Material) -> MatArg {
    let first = [TexSlot::Base, TexSlot::Mr, TexSlot::Normal, TexSlot::Emit, TexSlot::Height].into_iter().find_map(|s| m.tex(s));
    let Some(x) = first.and_then(|t| t.xf) else { return uv };
    let (s, c) = x.rotation.sin_cos();
    let ([sx, sy], [ox, oy]) = (x.scale, x.offset);
    add(o, "mapping", vec![
        ("p", uv),
        ("loc", MatArg::V([ox - sy * s, 1.0 - sy * c - oy, 0.0])),
        ("rot", MatArg::V([0.0, 0.0, -x.rotation.to_degrees()])),
        ("scale", MatArg::V([sx, sy, 1.0])),
    ])
}

/// Colour and alpha of a picture of the line at `p`.
fn picture(o: &mut MatGraph, m: &Material, slot: TexSlot, p: MatArg) -> [MatArg; 3] {
    let number = match slot {
        TexSlot::Base => [m.base[0], m.base[1], m.base[2]],
        TexSlot::Mr => [1.0, m.rough, m.metal],
        TexSlot::Emit => m.emit,
        TexSlot::Normal => [m.normal_scale, m.normal_scale, 1.0],
        _ => [1.0; 3],
    };
    let alpha = if slot == TexSlot::Base { m.base[3] } else { 1.0 };
    let same = |a: MatArg, b: MatArg| [a, b, MatArg::F(0.0)];
    let Some(t) = m.tex(slot) else {
        return same(match slot {
            TexSlot::Normal => MatArg::V([0.5, 0.5, 1.0]),
            _ => MatArg::V(number),
        }, MatArg::F(alpha));
    };
    let word = |w: &str| MatArg::Text(w.into());
    let data = !matches!(slot, TexSlot::Base | TexSlot::Emit);
    let img = add(o, "image", vec![
        ("file", MatArg::Text(t.src.to_string())),
        ("p", p),
        ("wrap", word(if t.wrap == Wrap::Clamp { "clamp" } else { "repeat" })),
        ("filter", word(if t.filter == Filter::Nearest { "nearest" } else { "linear" })),
        ("space", word(if data { "data" } else { "srgb" })),
    ]);
    let MatArg::N { node, .. } = img else { return same(img, MatArg::F(alpha)) };
    let a = MatArg::N { node, out: 1, comp: 0 };
    let a = if alpha == 1.0 { a } else { add(o, "mul", vec![("a", a), ("b", MatArg::F(alpha))]) };
    if number == [1.0; 3] {
        return same(img, a);
    }
    if slot == TexSlot::Normal {
        // around the middle, which is straight up
        let mid = [0.5, 0.5, 0.0];
        let d = add(o, "sub", vec![("a", img), ("b", MatArg::V(mid))]);
        let d = add(o, "mul", vec![("a", d), ("b", MatArg::V(number))]);
        return same(add(o, "add", vec![("a", d), ("b", MatArg::V(mid))]), a);
    }
    same(add(o, "mul", vec![("a", img), ("b", MatArg::V(number))]), a)
}

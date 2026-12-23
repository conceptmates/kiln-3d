//! What a library model gets before `add asset=` places it, so that it is right without a second edit: leaves let
//! light through, and a second copy of a thing that nature or hands made is not the twin of the first. Furniture
//! and lamps stay as they are: six equal chairs around a table are no mistake.

use kiln_ir::{AlphaMode, Id, Object, Scene};
use kiln_oracle::{Anim, Geo, MeshCache};

/// Light that a leaf lets through (the value of the `dark-leaves` fix).
pub const LEAF: f32 = 0.4;

const LEAVES: &[&str] = &[
    "leaf", "leaves", "needle", "petal", "frond", "foliage", "grass", "flower", "twig",
];
/// One side of these was never scanned, or they stand square in a room.
const FACING: &[&str] = &[
    "face", "cliff", "coast", "side", "box", "tray", "hose", "land", "board", "cans",
];

/// Cover colours of the second, third, .. copy of a book set (linear, times the brightness of the cover).
const COVERS: &[(&str, [f32; 3])] = &[
    ("green", [0.42, 0.95, 0.62]),
    ("red", [1.5, 0.4, 0.3]),
    ("blue", [0.4, 0.7, 1.45]),
    ("cream", [2.1, 1.9, 1.5]),
    ("grey", [0.75, 0.78, 0.85]),
    ("ochre", [1.7, 1.05, 0.35]),
];

/// Which kinds of things Poly Haven files a model under.
fn is(cats: &[String], list: &[&str]) -> bool {
    cats.iter().any(|c| list.contains(&c.as_str()))
}

fn named(name: &str, list: &[&str]) -> bool {
    name.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|w| list.contains(&w))
}

/// Leaves of a plant let light through: thin cut-out materials, and those named as leaves.
///
/// ```
/// let mut s = kiln_lang::parse("kiln 1\nscene s\nmat fern_leaves base=0.1,0.4,0.1\nmat pot base=0.5,0.3,0.2\nmat card base=0.1,0.4,0.1 alpha=mask\n").unwrap();
/// kiln_mcp::dress::leaves(&mut s, &["plants".into()]);
/// let t: Vec<f32> = s.materials.iter().map(|m| m.translucency).collect();
/// assert_eq!(t, [0.4, 0.0, 0.4]);
/// ```
pub fn leaves(s: &mut Scene, cats: &[String]) {
    if !is(
        cats,
        &["plants", "trees", "flowers", "grass", "potted plants"],
    ) {
        return;
    }
    for m in &mut s.materials {
        if (m.alpha != AlphaMode::Opaque || named(&m.name, LEAVES))
            && m.translucency == 0.0
            && m.subsurface == 0.0
            && m.transmission == 0.0
        {
            m.translucency = LEAF;
        }
    }
}

/// What makes copy number `copy` (2 = the second) of a model differ, the same on every run.
#[derive(Debug, Default, PartialEq)]
pub struct Variant {
    /// Turn about z in degrees, when `rot=` was not given.
    pub turn: f32,
    /// Size factor, when `scale=` was not given.
    pub size: f32,
    /// At most three words for the reply; empty: a plain copy.
    pub says: String,
}

/// Make the `copy`-th copy of a model its own: books change order and cover, plants, stones and food turn and
/// change size. `free`: was `rot=` / `scale=` left out?
pub fn vary(
    s: &mut Scene,
    cache: &mut MeshCache,
    id: &str,
    cats: &[String],
    copy: usize,
    free: (bool, bool),
) -> Variant {
    let mut v = Variant {
        size: 1.0,
        ..Default::default()
    };
    if copy < 2 {
        return v;
    }
    if is(cats, &["books"]) {
        let mixed = shuffle_row(s, cache, copy as u64);
        let (colour, rgb) = COVERS[(copy - 2) % COVERS.len()];
        let mut dyed = false;
        for m in &mut s.materials {
            // the pages stay paper
            if named(&m.name, &["paper", "pages", "page"]) {
                continue;
            }
            let [r, g, b] = rgb;
            let p = format!("l=dot(base,rgb(0.3,0.6,0.1));base=mix(base,l*rgb({r},{g},{b}),0.85)");
            m.extras.insert("jolteon_shader".into(), p.into());
            dyed = true;
        }
        v.says = match (mixed, dyed) {
            (true, true) => format!("new order, {colour}"),
            (true, false) => "new order".into(),
            (false, true) => colour.into(),
            _ => String::new(),
        };
    } else if is(
        cats,
        &[
            "plants",
            "trees",
            "flowers",
            "grass",
            "rocks",
            "food",
            "potted plants",
        ],
    ) && !named(id, FACING)
    {
        let mut w = vec![];
        if free.0 {
            // the golden angle: no two of the first dozens look the same way
            v.turn = ((copy - 1) as f32 * 137.5 % 360.0).round();
            w.push("turned");
        }
        if free.1 {
            v.size = [0.92, 1.07, 0.96, 1.12, 0.88][(copy - 2) % 5];
            w.push(if v.size < 1.0 { "smaller" } else { "larger" });
        }
        v.says = w.join(", ");
    }
    v
}

/// Put things that stand in a row in another order, with the same gaps. False: no row of four or more.
fn shuffle_row(s: &mut Scene, cache: &mut MeshCache, seed: u64) -> bool {
    let anim = Anim::load(s, &mut cache.assets);
    let g = Geo::build(s, &anim, cache, s.timeline.start);
    let root = |o: &Object| o.parent.is_none();
    // (object, low, high) on each axis
    let bb: Vec<(Id, [f32; 3], [f32; 3])> = s
        .objects
        .iter()
        .filter(|o| root(o))
        .filter_map(|o| {
            let i = g.inst(o.id)?;
            Some((o.id, g.insts[i].bb.min, g.insts[i].bb.max))
        })
        .collect();
    if bb.len() < 4 || bb.len() != s.objects.iter().filter(|o| root(o)).count() {
        return false;
    }
    let mid = |b: &(Id, [f32; 3], [f32; 3]), k: usize| (b.1[k] + b.2[k]) * 0.5;
    let spread = |k: usize| {
        let (a, b) = bb.iter().fold((f32::MAX, f32::MIN), |(a, b), x| {
            (a.min(mid(x, k)), b.max(mid(x, k)))
        });
        b - a
    };
    let k = if spread(0) >= spread(1) { 0 } else { 1 };
    let mut row: Vec<(Id, f32, f32)> = bb.iter().map(|b| (b.0, b.1[k], b.2[k])).collect();
    row.sort_by(|a, b| a.1.total_cmp(&b.1));
    // side by side, not one on the other
    if row
        .windows(2)
        .any(|w| w[1].1 < w[0].2 - 0.25 * (w[0].2 - w[0].1))
    {
        return false;
    }
    let gaps: Vec<f32> = row.windows(2).map(|w| w[1].1 - w[0].2).collect();
    let mut order: Vec<usize> = (0..row.len()).collect();
    let mut r = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for i in (1..order.len()).rev() {
        r = r
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        order.swap(i, (r >> 33) as usize % (i + 1));
    }
    let mut at = row[0].1;
    for (n, &i) in order.iter().enumerate() {
        let (id, lo, hi) = row[i];
        if let Some(o) = s.objects.iter_mut().find(|o| o.id == id) {
            o.xf.pos[k] += at - lo;
        }
        at += hi - lo + gaps.get(n).copied().unwrap_or(0.0);
    }
    true
}

/// How many copies of library model `id` the scene lines have.
///
/// ```
/// let l = [
///     "mesh A_box from \"assets/polyhaven/box_01_1k/box_01_1k.gltf#b\"",
///     "obj A",
///     "obj A_b1 mesh=A_box parent=A",
///     "obj A_b2 mesh=A_box parent=A",
/// ];
/// assert_eq!(kiln_mcp::dress::copies(l.iter().copied(), "box_01"), 1);
/// assert_eq!(kiln_mcp::dress::copies(l.iter().copied(), "box_0"), 0);
/// ```
pub fn copies<'a>(lines: impl Iterator<Item = &'a str> + Clone, id: &str) -> usize {
    use crate::text::{kv, tokens, unquote};
    let dir = format!("assets/polyhaven/{id}_");
    let mine = |rest: &str| rest.split('/').next().is_some_and(|r| !r.contains('_'));
    let meshes: std::collections::HashSet<String> = lines
        .clone()
        .filter(|l| l.starts_with("mesh ") && l.split_once(&dir).is_some_and(|x| mine(x.1)))
        .filter_map(|l| Some(unquote(&tokens(l).get(1)?.text)))
        .collect();
    if meshes.is_empty() {
        return 0;
    }
    let of = |l: &str, key: &str| {
        tokens(l).iter().find_map(|t| match kv(&t.text) {
            Some((k, v)) if k == key => Some(unquote(v)),
            _ => None,
        })
    };
    let roots: std::collections::HashSet<String> = lines
        .filter(|l| l.starts_with("obj ") && of(l, "mesh").is_some_and(|m| meshes.contains(&m)))
        .map(|l| of(l, "parent").unwrap_or_else(|| l.to_string()))
        .collect();
    roots.len()
}
